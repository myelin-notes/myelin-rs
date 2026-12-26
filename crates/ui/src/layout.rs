use gpui::{App, Global, Window};

const SMALL_DESKTOP_BELOW: f32 = 768.;
const TABLET_MIN_EDGE: f32 = 700.;
const MOBILE: bool = cfg!(any(target_os = "ios", target_os = "android"));

/// Phone and Tablet come from the device, Desktop and SmallDesktop from the window width.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FormFactor {
    Phone,
    Tablet,
    SmallDesktop,
    Desktop,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Layout {
    pub form_factor: FormFactor,
}

impl Global for Layout {}

/// Lays out as this device class whatever the window says, so tests reach the phone and tablet screens.
pub struct ForceLayout(pub FormFactor);

impl Global for ForceLayout {}

impl Layout {
    /// Called once per frame by the app root; only writes the global when the class changes.
    pub fn update(window: &Window, cx: &mut App) {
        let form_factor = if let Some(forced) = cx.try_global::<ForceLayout>() {
            forced.0
        } else if MOBILE {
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
            if edge < TABLET_MIN_EDGE {
                FormFactor::Phone
            } else {
                FormFactor::Tablet
            }
        } else if *crate::env::FORCE_TABLET_LAYOUT {
            FormFactor::Tablet
        } else if f32::from(window.viewport_size().width) < SMALL_DESKTOP_BELOW {
            FormFactor::SmallDesktop
        } else {
            FormFactor::Desktop
        };
        let next = Layout { form_factor };
        if cx.try_global::<Layout>() != Some(&next) {
            cx.set_global(next);
        }
    }

    pub fn get(cx: &App) -> Layout {
        cx.try_global::<Layout>().copied().unwrap_or(Layout {
            form_factor: FormFactor::Desktop,
        })
    }

    pub fn comfortable(self) -> bool {
        matches!(self.form_factor, FormFactor::Phone | FormFactor::Tablet)
    }

    pub fn phone(self) -> bool {
        self.form_factor == FormFactor::Phone
    }
}
