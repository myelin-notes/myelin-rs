use gpui::{App, Global, Window};

const COMPACT_BELOW: f32 = 768.;
const WIDE_FROM: f32 = 1200.;

// Debug builds only: `MYELIN_TOUCH=1` previews Touch density on desktop.
static FORCE_TOUCH: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| cfg!(debug_assertions) && std::env::var_os("MYELIN_TOUCH").is_some());

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Width {
    Compact,
    Regular,
    Wide,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Input {
    Pointer,
    Touch,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Layout {
    pub width: Width,
    pub input: Input,
}

impl Global for Layout {}

impl Layout {
    /// Called once per frame by the app root; only writes the global when the class changes.
    pub fn update(window: &Window, cx: &mut App) {
        let w: f32 = window.viewport_size().width.into();
        let width = if w < COMPACT_BELOW {
            Width::Compact
        } else if w < WIDE_FROM {
            Width::Regular
        } else {
            Width::Wide
        };
        let input = if cfg!(any(target_os = "ios", target_os = "android")) || *FORCE_TOUCH { Input::Touch } else { Input::Pointer };
        let next = Layout { width, input };
        if cx.try_global::<Layout>() != Some(&next) {
            cx.set_global(next);
        }
    }

    pub fn get(cx: &App) -> Layout {
        cx.try_global::<Layout>().copied().unwrap_or(Layout { width: Width::Regular, input: Input::Pointer })
    }

    pub fn touch(self) -> bool {
        self.input == Input::Touch
    }

    pub fn compact(self) -> bool {
        self.width == Width::Compact
    }
}
