use super::{
    canvas_style::CanvasStyleEditor,
    parts::{ActionCard, OptionsRow, ToggleRow, icon_box, opt, panel, row_surface, section_header, stack, text_block},
};
use gpui::{App, ElementId, FontWeight, SharedString, Window, div, prelude::*};
use std::time::Duration;
use ui::{
    Button, Choice, Icon, Layout, Menu, Item, Separator, Size, TextInput, Variant, icon,
    components::Lead,
    theme::{Mode, Theme},
};

const MOD_KEY: &str = if cfg!(target_vendor = "apple") { "⌘" } else { "Ctrl" };
const MOBILE: bool = cfg!(any(target_os = "ios", target_os = "android"));

#[derive(IntoElement)]
pub struct Appearance;

impl RenderOnce for Appearance {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let p = &th.tokens.palette;
        let current = Theme::mode(cx);
        let mut options = div().flex().flex_wrap().gap(sp.sm);
        for (id, label, i, mode) in [("light", "Light", Icon::Sun, Mode::Light), ("dark", "Dark", Icon::Moon, Mode::Dark), ("system", "System", Icon::Monitor, Mode::System)] {
            let on = current == mode;
            let color = if on { p.primary } else { p.muted };
            options = options.child(
                Choice::new(format!("settings.appearance.theme.{id}"), label)
                    .card()
                    .selected(on)
                    .on_click(move |_, w, cx| Theme::set_mode(mode, w, cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(sp.sm)
                            .px(sp.xs)
                            .child(icon(i).size(sp.icon).text_color(color))
                            .child(th.text(div(), &th.recipes.text.muted).text_color(color).font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).child(label)),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(sp.xl + sp.md)
            .child(div().child(section_header(&th, "Theme", "Appearance")).child(options))
            .child(div().child(section_header(&th, "Canvas Style", "Surface Layer")).child(CanvasStyleEditor))
    }
}

const LANGUAGES: [(&str, &str); 5] = [("en", "English"), ("es", "Español"), ("fr", "Français"), ("tr", "Türkçe"), ("zh-hans", "简体中文")];

#[derive(IntoElement)]
pub struct Language;

impl RenderOnce for Language {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let state = window.use_keyed_state("settings.language.state", cx, |_, _| 0usize);
        let cur = *state.read(cx);
        let mut menu = Menu::new("settings.language.menu");
        for (i, (code, name)) in LANGUAGES.into_iter().enumerate() {
            let st = state.clone();
            menu = menu.item(
                Item::new(code, name)
                    .radio(i == cur)
                    .shortcut(code.split('-').next().unwrap_or(code))
                    .on_select(move |_, cx| {
                        st.update(cx, |v, cx| {
                            *v = i;
                            cx.notify();
                        })
                    }),
            );
        }
        div()
            .child(section_header(&th, "Language", "Interface"))
            .child(div().flex().child(menu.dropdown(Button::new("settings.language.picker", LANGUAGES[cur].1).variant(Variant::Outline).icon_end(Icon::ChevronDown), window, cx)))
    }
}

#[derive(IntoElement)]
pub struct Input;

impl RenderOnce for Input {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let layout = Layout::get(cx);
        let phone = MOBILE && layout.compact();
        div()
            .child(section_header(&th, "Input", "Pen & Touch"))
            .child(
                stack(&th)
                    .when(!phone, |e| {
                        e.child(OptionsRow::new(
                            "settings.input.toolbar-side",
                            "Toolbar side",
                            "Which edge of the canvas the tools toolbar sits on. Left-handed writers may prefer the right.",
                            vec![opt("left", "Left", Lead::Icon(Icon::PanelLeft)), opt("right", "Right", Lead::Icon(Icon::PanelRight))],
                            0,
                        ))
                    })
                    .child(OptionsRow::new(
                        "settings.input.mode",
                        "Drawing input",
                        "Pen: draw with a stylus and pan with your finger. Touch: draw with your finger, and pan or zoom with two fingers.",
                        vec![opt("pen", "Pen", Lead::Icon(Icon::PenLine)), opt("touch", "Touch", Lead::Icon(Icon::Hand))],
                        1,
                    ))
                    .child(ToggleRow::new(
                        "settings.input.pen-barrel",
                        "Switch to eraser immediately",
                        "Switch to the eraser as soon as the pen button is pressed. When off, apply the switch after the pen lifts.",
                        false,
                    )),
            )
    }
}

#[derive(IntoElement)]
pub struct Editing;

impl RenderOnce for Editing {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        div().child(section_header(&th, "Page Frame Editing", "Document View")).child(
            stack(&th)
                .child(OptionsRow::new(
                    "settings.editing.layout",
                    "Default page layout",
                    "Choose how new documents arrange content. Columns applies to PDFs only, and Continuous to page frames only.",
                    vec![
                        opt("vertical", "Pages", Lead::Icon(Icon::Rows3)),
                        opt("continuous", "Continuous", Lead::Icon(Icon::GalleryVertical)),
                        opt("horizontal", "Columns", Lead::Icon(Icon::Columns3)),
                    ],
                    0,
                ))
                .child(ToggleRow::new(
                    "settings.editing.fit-whole-page",
                    "Fit whole page when editing",
                    "Zoom out to show the full page height when entering page-frame edit mode.",
                    true,
                ))
                .child(ToggleRow::new(
                    "settings.editing.hover-preview",
                    "Show hover previews for note links",
                    "Reveal a thumbnail and title when you hover a linked note.",
                    true,
                ))
                .child(ToggleRow::new(
                    "settings.editing.require-modifier",
                    format!("Require {MOD_KEY}-click to follow links"),
                    format!("When off, a plain click follows note links and hyperlinks. When on, hold {MOD_KEY} to follow, so single clicks place the cursor."),
                    true,
                ))
                .child(ToggleRow::new(
                    "settings.editing.rename-references",
                    "Always update links after renaming notes",
                    "When off, Myelin Notes asks before changing linked mentions after a note is renamed.",
                    false,
                )),
        )
    }
}

// (id, label, size in MB, description); the bundled Base model is the only one on disk without Pro.
const MODELS: [(&str, &str, u32, &str); 3] = [
    ("base", "Base", 0, "Fast on any device. Fine for clear speech but makes more mistakes."),
    ("small", "Small", 488, "More accurate than Base. Runs well on most tablets and computers."),
    ("large-v3-turbo", "Large v3 Turbo", 1624, "The most accurate. Computers only, and best with a GPU. Live transcripts may fall behind on older machines."),
];

#[derive(IntoElement)]
pub struct Transcription;

impl RenderOnce for Transcription {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let size_style = &th.recipes.text.muted;
        let mut list = div().id("settings.transcription.models").flex().flex_col();
        for (id, label, mb, desc) in MODELS {
            let installed = mb == 0;
            list = list.child(Separator::horizontal()).child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp.md)
                    .pr(sp.lg)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(!installed, |e| e.opacity(0.6))
                            .child(
                                Choice::new(format!("settings.transcription.model.{id}"), label).radio().selected(installed).child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(sp.xs / 2.)
                                        .child(
                                            div()
                                                .flex()
                                                .items_baseline()
                                                .gap(sp.sm)
                                                .child(th.text(div(), &th.recipes.text.label).child(label))
                                                .child(th.text(div(), &size_style).child(if installed { SharedString::from("Included") } else { format!("{mb} MB").into() })),
                                        )
                                        .child(th.text(div(), &th.recipes.text.muted).child(desc)),
                                ),
                            ),
                    )
                    .when(!installed, |e| {
                        e.child(
                            Button::new(format!("settings.transcription.download.{id}"), "Download")
                                .icon(Icon::Download)
                                .variant(Variant::Outline)
                                .size(Size::Sm)
                                .on_click(|_, w, cx| crate::dialogs::upgrade(crate::dialogs::Feature::Transcription, w, cx)),
                        )
                    }),
            );
        }
        div().child(section_header(&th, "Transcription", "On-device")).child(
            panel(&th).overflow_hidden().child(
                div().px(sp.lg).py(sp.md).child(text_block(
                    &th,
                    "Speech-to-text model",
                    "Turns audio recordings into searchable text. Runs entirely on this device, so audio never leaves it. Larger models are more accurate but slower.",
                )),
            )
            .child(list),
        )
    }
}

#[derive(IntoElement)]
pub struct Data;

impl RenderOnce for Data {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        div().child(section_header(&th, "Data", "Workspace")).child(
            stack(&th)
                .child(ActionCard::new(
                    "settings.data.export-obsidian",
                    Icon::FolderOutput,
                    "Export as Obsidian Vault",
                    "Save your whole workspace to a folder as an Obsidian-compatible vault. Notes become Markdown with frontmatter; other files are copied and the folder structure is preserved.",
                    "Export",
                ))
                .child(ActionCard::new(
                    "settings.data.export-json",
                    Icon::FileBraces,
                    "Export Workspace as JSON",
                    "Save your whole workspace to a folder as JSON. Each note becomes a JSON file encoding its strokes, text, and embedded media (binaries as base64); other files are copied and the folder structure is preserved.",
                    "Export",
                )),
        )
    }
}

#[derive(IntoElement)]
pub struct Privacy;

impl RenderOnce for Privacy {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let hover = row_surface(&th, true);
        div().child(section_header(&th, "Privacy", "Usage Data")).child(
            stack(&th)
                .child(ToggleRow::new(
                    "settings.privacy.analytics",
                    "Share anonymous usage analytics",
                    "Send anonymous product analytics and error reports to help improve Myelin Notes. When off, nothing is sent.",
                    false,
                ))
                .child(
                    panel(&th)
                        .id("settings.privacy.policy")
                        .role(gpui::Role::Button)
                        .aria_label("Privacy policy")
                        .accessibility_id("settings.privacy.policy")
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(sp.lg)
                        .px(sp.lg)
                        .py(sp.md)
                        .cursor_pointer()
                        .focusable()
                        .tab_stop(true)
                        .hover_style(move |s| ui::theme::Theme::paint(s, &hover))
                        .child(text_block(
                            &th,
                            "Privacy policy",
                            "What leaves your device, who receives it, and how long it is kept. Opens trymyelin.app in your browser.",
                        ))
                        .child(icon(Icon::ArrowUpRight).size(sp.icon).flex_none().text_color(th.tokens.palette.muted)),
                ),
        )
    }
}

#[derive(IntoElement)]
pub struct Mcp;

impl RenderOnce for Mcp {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let layout = Layout::get(cx);
        let sp = th.space(layout);
        let p = &th.tokens.palette;
        let prompt = "Install the Myelin Notes MCP server for this running desktop app. Use Streamable HTTP with the endpoint http://127.0.0.1:3846/mcp. Name the server myelin. This server is local to this computer, so Myelin Notes must stay open with MCP enabled.";
        let copied = window.use_keyed_state(ElementId::from("settings.mcp.copied"), cx, |_, _| false);
        let done = *copied.read(cx);
        let mono = &th.recipes.text.mono;
        let copy = Button::new("settings.mcp.copy", if done { "Copied" } else { "Copy" })
            .icon(if done { Icon::Check } else { Icon::ClipboardCopy })
            .variant(Variant::Outline)
            .size(Size::Sm)
            .on_click(move |_, w, cx| {
                copied.update(cx, |v, cx| {
                    *v = true;
                    cx.notify();
                });
                let back = copied.clone();
                w.spawn(cx, async move |cx| {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    back.update(cx, |v, cx| {
                        *v = false;
                        cx.notify();
                    });
                })
                .detach();
            });
        div().child(section_header(&th, "Model Context Protocol", "AI Agents")).child(
            stack(&th)
                .child(
                    ToggleRow::new(
                        "settings.mcp.enabled",
                        "Enable local MCP server",
                        "Expose this running Myelin Notes app to local AI agents on 127.0.0.1.",
                        false,
                    )
                    .intercept(|w, cx| crate::dialogs::upgrade(crate::dialogs::Feature::Agents, w, cx)),
                )
                .child(
                    panel(&th)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(sp.lg)
                        .px(sp.lg)
                        .py(sp.md)
                        .child(text_block(&th, "Local port", "The server restarts on the new port when you leave the field."))
                        .child(div().w(sp.xl * 4.).flex_none().child(TextInput::new("settings.mcp.port", "Local port").value("3846"))),
                )
                .child(ToggleRow::new(
                    "settings.mcp.direct-writes",
                    "Allow direct MCP writes",
                    "Permit agents to create page frames and replace page-frame Markdown.",
                    false,
                ))
                .child(
                    panel(&th)
                        .flex()
                        .flex_col()
                        .gap(sp.md)
                        .px(sp.lg)
                        .py(sp.md)
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .justify_between()
                                .gap(sp.lg)
                                .child(text_block(&th, "Agent install prompt", "Copy this into your agent to connect it to this running app."))
                                .child(copy),
                        )
                        .child(
                            th.text(div(), &mono)
                                .p(sp.md)
                                .rounded(th.tokens.radius.lg)
                                .border_1()
                                .border_color(p.border)
                                .bg(p.card)
                                .child(prompt),
                        ),
                ),
        )
    }
}

#[derive(IntoElement)]
pub struct Pro;

impl RenderOnce for Pro {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let layout = Layout::get(cx);
        let sp = th.space(layout);
        let compact = layout.compact();
        div().child(section_header(&th, "Myelin Notes Pro", "Upgrade")).child(
            stack(&th)
                .child(ActionCard::new(
                    "settings.pro.buy",
                    Icon::Sparkles,
                    "Buy Pro",
                    "A one-time purchase from the Myelin website.",
                    "Buy Pro",
                ))
                .child(
                    panel(&th)
                        .flex()
                        .gap(sp.md)
                        .px(sp.lg)
                        .py(sp.md)
                        .when(compact, |e| e.flex_col())
                        .when(!compact, |e| e.items_center())
                        .child(
                            div().flex().flex_1().min_w_0().items_center().gap(sp.lg).child(icon_box(&th, sp, Icon::KeyRound)).child(text_block(
                                &th,
                                "License key",
                                "Paste the key from your purchase email. One key works on up to 3 devices.",
                            )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(sp.sm)
                                .when(!compact, |e| e.w(sp.xl * 14.))
                                .child(div().flex_1().child(TextInput::new("settings.pro.license", "License key")))
                                .child(Button::new("settings.pro.activate", "Activate").variant(Variant::Outline).icon_end(Icon::ArrowRight)),
                        ),
                ),
        )
    }
}

#[derive(IntoElement)]
pub struct About;

impl RenderOnce for About {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let sp = th.space(Layout::get(cx));
        let row = || panel(&th).flex().items_center().justify_between().gap(sp.lg).px(sp.lg).py(sp.md);
        div().flex().flex_col().gap(sp.md).child(section_header(&th, "About", "Application")).child(
            row()
                .child(text_block(&th, "Version", "The version of Myelin Notes currently installed."))
                .child(th.text(div(), &th.recipes.text.mono).child(env!("CARGO_PKG_VERSION"))),
        ).child(
            row()
                .child(text_block(&th, "What's new", "See what changed in recent versions."))
                .child(Button::new("settings.about.whats-new", "What's new").variant(Variant::Outline).size(Size::Sm).on_click(|_, w, cx| crate::dialogs::whats_new(w, cx))),
        )
    }
}
