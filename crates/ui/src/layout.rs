use gpui::{App, Global, Window};

const SMALL_DESKTOP_BELOW: f32 = 768.;
const TABLET_MIN_EDGE: f32 = 700.;
const MOBILE: bool = cfg!(any(target_os = "ios", target_os = "android"));

// Debug builds only: `MYELIN_TOUCH=1` previews comfortable density on desktop.
static FORCE_TOUCH: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| cfg!(debug_assertions) && std::env::var_os("MYELIN_TOUCH").is_some());

/// Phone and Tablet come from the device, Desktop and SmallDesktop from the window width.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FormFactor {
    Phone,
    Tablet,
    SmallDesktop,
    Desktop,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Density {
    Dense,
    Comfortable,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Layout {
    pub form_factor: FormFactor,
    pub density: Density,
}

impl Global for Layout {}

impl Layout {
    /// Called once per frame by the app root; only writes the global when the class changes.
    pub fn update(window: &Window, cx: &mut App) {
        let form_factor = if MOBILE {
            // The display's short edge, not the window's, so split-screen or rotation can't turn a tablet into a phone.
            let edge = window.display(cx).map_or_else(
                || {
                    let v = window.viewport_size();
                    f32::from(v.width.min(v.height))
                },
                |d| {
                    let s = d.bounds().size;
                    f32::from(s.width.min(s.height))
                },
            );
            if edge < TABLET_MIN_EDGE { FormFactor::Phone } else { FormFactor::Tablet }
        } else if f32::from(window.viewport_size().width) < SMALL_DESKTOP_BELOW {
            FormFactor::SmallDesktop
        } else {
            FormFactor::Desktop
        };
        let density = if MOBILE || *FORCE_TOUCH { Density::Comfortable } else { Density::Dense };
        let next = Layout { form_factor, density };
        if cx.try_global::<Layout>() != Some(&next) {
            cx.set_global(next);
        }
    }

    pub fn get(cx: &App) -> Layout {
        cx.try_global::<Layout>().copied().unwrap_or(Layout { form_factor: FormFactor::Desktop, density: Density::Dense })
    }

    pub fn comfortable(self) -> bool {
        self.density == Density::Comfortable
    }

    pub fn phone(self) -> bool {
        self.form_factor == FormFactor::Phone
    }

    pub fn tablet(self) -> bool {
        self.form_factor == FormFactor::Tablet
    }

    /// Desktop window too narrow for a persistent sidebar, which becomes an overlay drawer.
    pub fn drawer(self) -> bool {
        self.form_factor == FormFactor::SmallDesktop
    }
}
