mod folder_settings;
mod import;
mod move_item;
mod tags;
mod upgrade;
mod whats_new;

pub use folder_settings::folder_settings;
pub use import::import_picker;
pub use move_item::move_item;
pub use tags::{delete_tag, manage_tags, new_tag};
#[allow(unused_imports)]
pub use upgrade::{Feature, upgrade};
#[allow(unused_imports)]
pub use whats_new::whats_new;

use gpui::{Div, ParentElement as _, SharedString, div};
use ui::Theme;

pub(crate) fn section_label(th: &Theme, text: impl Into<SharedString>) -> Div {
    th.text(div(), &th.recipes.menu.label).child(text.into())
}
