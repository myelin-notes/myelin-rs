use gpui::{App, Global};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Home,
    Canvas,
    Settings,
    Library,
}

pub struct Nav(pub Screen);

impl Global for Nav {}

pub fn current(cx: &App) -> Screen {
    cx.try_global::<Nav>().map_or(Screen::Home, |n| n.0)
}

pub fn go(screen: Screen, cx: &mut App) {
    cx.set_global(Nav(screen));
    cx.refresh_windows();
}
