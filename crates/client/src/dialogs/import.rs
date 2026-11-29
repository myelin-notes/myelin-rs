use super::section_label;
use gpui::{AppContext as _, Context, IntoElement, Render, Window, div, prelude::*, relative};
use std::time::Duration;
use ui::{Button, Choice, Dialog, Icon, Layout, Theme, Variant, icon, overlay};

struct Provider {
    id: &'static str,
    icon: Icon,
    label: &'static str,
    description: &'static str,
    title: &'static str,
    name: &'static str,
    lines: &'static [(Icon, &'static str)],
    skipped: Option<&'static str>,
    conflict: bool,
    summary: &'static str,
}

// ponytail: brand marks are not bundled, so each source gets a generic icon.
const PROVIDERS: &[Provider] = &[
    Provider {
        id: "files",
        icon: Icon::Import,
        label: "Files",
        description: "Markdown, PDFs, images, and video from your computer.",
        title: "Import Files",
        name: "4 files selected",
        lines: &[(Icon::FileText, "2 notes"), (Icon::Image, "2 media files")],
        skipped: Some("1 unsupported file will be skipped"),
        conflict: false,
        summary: "Imported 4 files",
    },
    Provider {
        id: "goodnotes",
        icon: Icon::BookOpen,
        label: "Import from Goodnotes",
        description: "A Goodnotes folder exported as PDFs.",
        title: "Import Goodnotes ZIP",
        name: "Goodnotes export",
        lines: &[(Icon::FileText, "18 PDFs")],
        skipped: None,
        conflict: true,
        summary: "Imported 18 PDFs",
    },
    Provider {
        id: "onenote",
        icon: Icon::Book,
        label: "Import from OneNote",
        description: "A .onepkg notebook or .one section exported from OneNote.",
        title: "Import OneNote",
        name: "Lecture notebook",
        lines: &[(Icon::Files, "42 pages"), (Icon::FileText, "5 sections")],
        skipped: Some("2 pages could not be imported"),
        conflict: true,
        summary: "Imported 40 pages",
    },
    Provider {
        id: "obsidian",
        icon: Icon::Network,
        label: "Import from Obsidian",
        description: "A vault folder, with its notes and attachments.",
        title: "Import Obsidian Vault",
        name: "Research vault",
        lines: &[(Icon::FileText, "128 notes"), (Icon::Image, "36 media files")],
        skipped: Some("4 unsupported files will be skipped"),
        conflict: true,
        summary: "Imported 128 notes and 36 media files",
    },
    Provider {
        id: "jupyter",
        icon: Icon::Code,
        label: "Jupyter Notebook",
        description: "A .ipynb notebook, with its Markdown and code cells. Format v4 or newer.",
        title: "Import Jupyter Notebooks",
        name: "2 notebooks selected",
        lines: &[(Icon::FileText, "2 notes")],
        skipped: None,
        conflict: false,
        summary: "Imported 2 notebooks",
    },
    Provider {
        id: "workspace",
        icon: Icon::FileBraces,
        label: "Workspace JSON",
        description: "A folder exported from Myelin.",
        title: "Import Workspace JSON",
        name: "myelin-export",
        lines: &[(Icon::FileText, "64 notes"), (Icon::Image, "9 media files")],
        skipped: None,
        conflict: true,
        summary: "Imported 64 notes and 9 media files",
    },
];

const STEPS: usize = 12;

enum Phase {
    Preview,
    Importing(usize),
    Summary,
}

struct Job {
    p: &'static Provider,
    phase: Phase,
    replace: bool,
}

impl Job {
    fn run(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Importing(0);
        cx.notify();
        cx.spawn(async move |this, cx| {
            for step in 1..=STEPS {
                cx.background_executor().timer(Duration::from_millis(90)).await;
                if this.update(cx, |j, cx| {
                    j.phase = Phase::Importing(step);
                    cx.notify();
                }).is_err() {
                    return;
                }
            }
            this.update(cx, |j, cx| {
                j.phase = Phase::Summary;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for Job {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let p = &th.tokens.palette;
        let panel = |e: gpui::Div| e.flex().flex_col().gap(sp.sm).p(sp.md).rounded(th.tokens.radius.lg).bg(p.surface);
        let body = match self.phase {
            Phase::Preview => {
                let mut col = div().flex().flex_col().gap(sp.md).child(
                    panel(div())
                        .child(div().font_weight(gpui::FontWeight::MEDIUM).text_color(p.fg).child(self.p.name))
                        .children(self.p.lines.iter().map(|(i, t)| {
                            div().flex().items_center().gap(sp.sm).text_color(p.fg_soft).child(icon(*i).size(sp.icon_sm)).child(*t)
                        }))
                        .children(self.p.skipped.map(|s| div().text_size(th.tokens.text.small).text_color(p.muted).child(s))),
                );
                if self.p.conflict {
                    let replace = self.replace;
                    col = col.child(
                        panel(div())
                            .child(div().flex().items_center().gap(sp.sm).font_weight(gpui::FontWeight::MEDIUM).text_color(p.fg).child(icon(Icon::TriangleAlert).size(sp.icon)).child("A folder with this name already exists"))
                            .child(
                                ui::RadioGroup::new("dialogs.import.conflict", "Conflict")
                                    .option("dialogs.import.conflict.rename", "Keep both (rename)")
                                    .option("dialogs.import.conflict.replace", "Replace existing")
                                    .selected(replace as usize)
                                    .on_change({
                                        let me = cx.entity();
                                        move |i, _, cx| me.update(cx, |this, cx| {
                                            this.replace = i == 1;
                                            cx.notify();
                                        })
                                    }),
                            ),
                    );
                }
                col.into_any_element()
            }
            Phase::Importing(step) => {
                let r = &th.recipes.slider;
                div()
                    .flex()
                    .flex_col()
                    .gap(sp.sm)
                    .child(
                        ui::Theme::surface(div().w_full().h(r.thickness), &r.track)
                            .child(div().h_full().w(relative(step as f32 / STEPS as f32)).rounded_full().bg(r.fill)),
                    )
                    .child(div().text_color(p.fg_soft).child(format!("Importing {} of {STEPS}...", step.max(1))))
                    .child(section_label(&th, self.p.name))
                    .into_any_element()
            }
            Phase::Summary => div()
                .flex()
                .flex_col()
                .gap(sp.sm)
                .child(
                    div().flex().items_center().gap(sp.sm).font_weight(gpui::FontWeight::MEDIUM).text_color(p.fg).child(icon(Icon::CircleCheck).size(sp.icon).text_color(p.success)).child("Import complete"),
                )
                .child(panel(div()).child(div().text_color(p.fg_soft).child(self.p.summary)))
                .into_any_element(),
        };
        let mut actions = div().flex().justify_end().gap(sp.sm);
        match self.phase {
            Phase::Preview => {
                actions = actions
                    .child(Button::new("dialogs.import.cancel", "Cancel").variant(Variant::Outline).on_click(|_, w, cx| overlay::close(w, cx, "library.import-job")))
                    .child(Button::new("dialogs.import.run", "Import").on_click(cx.listener(|this, _, _, cx| this.run(cx))));
            }
            Phase::Importing(_) => {}
            Phase::Summary => {
                actions = actions.child(Button::new("dialogs.import.done", "Done").on_click(|_, w, cx| overlay::close(w, cx, "library.import-job")));
            }
        }
        div().flex().flex_col().gap(sp.lg).child(body).child(actions)
    }
}

fn open_job(p: &'static Provider, window: &mut Window, cx: &mut gpui::App) {
    let view = cx.new(|_| Job { p, phase: Phase::Preview, replace: false });
    Dialog::new("library.import-job", p.title).body(move |_, _| view.clone().into_any_element()).open(window, cx);
}

pub fn import_picker(window: &mut Window, cx: &mut gpui::App) {
    Dialog::new("library.import-picker", "Import")
        .description("Choose what you want to bring into your library.")
        .body(|_, cx| {
            let th = Theme::get(cx);
            let sp = th.space(Layout::get(cx));
            let p = &th.tokens.palette;
            div()
                .flex()
                .flex_col()
                .gap(sp.sm)
                .children(PROVIDERS.iter().map(|pr| {
                    Choice::new(format!("library.import-picker.{}", pr.id), pr.label)
                        .card()
                        .on_click(move |_, w, cx| {
                            overlay::close(w, cx, "library.import-picker");
                            open_job(pr, w, cx);
                        })
                        .child(
                            div()
                                .size(sp.control_lg)
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(th.tokens.radius.md)
                                .bg(p.control)
                                .child(icon(pr.icon).size(sp.icon).text_color(p.fg_soft)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().font_weight(gpui::FontWeight::MEDIUM).text_color(p.fg).child(pr.label))
                                .child(div().text_size(th.tokens.text.small).text_color(p.muted).child(pr.description)),
                        )
                        .child(icon(Icon::ChevronRight).size(sp.icon).text_color(p.muted))
                }))
                .into_any_element()
        })
        .open(window, cx);
}
