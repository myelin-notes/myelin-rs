use super::sample::{self, Rgb};
use crate::session::Tool;
use ui::Icon;

pub enum Opt {
    Color { key: &'static str, label: &'static str, palette: &'static [Rgb], custom: bool },
    Size { key: &'static str, label: &'static str, min: f32, max: f32, step: f32, default: f32, stepper: bool },
    Choice { key: &'static str, label: &'static str, choices: &'static [(&'static str, Option<Icon>)] },
    Toggle { key: &'static str, label: &'static str, default: bool },
    Font { key: &'static str, label: &'static str },
    Flag { key: &'static str, label: &'static str },
}

pub struct ToolDef {
    pub id: &'static str,
    pub label: &'static str,
    pub icon: Icon,
    pub hotkey: Option<&'static str>,
    /// The `Session` tool this button selects; the rest only change which button looks active.
    pub session: Option<Tool>,
    pub options: &'static [Opt],
}

const SOLID_DASHED: &[(&str, Option<Icon>)] = &[("Solid", None), ("Dashed", None)];
const ERASER_MODES: &[(&str, Option<Icon>)] = &[("Stroke", Some(Icon::Eraser)), ("Precise", Some(Icon::SplinePointer))];
const SELECT_MODES: &[(&str, Option<Icon>)] = &[("Rectangle", Some(Icon::SquareDashed)), ("Lasso", Some(Icon::Lasso))];

pub const TOOLS: &[ToolDef] = &[
    ToolDef {
        id: "select",
        label: "Select",
        icon: Icon::MousePointer2,
        hotkey: Some("V"),
        session: Some(Tool::Select),
        options: &[Opt::Choice { key: "mode", label: "Mode", choices: SELECT_MODES }],
    },
    ToolDef {
        id: "pen",
        label: "Pen",
        icon: Icon::PenTool,
        hotkey: Some("P"),
        session: Some(Tool::Pen),
        options: &[
            Opt::Color { key: "color", label: "Color", palette: sample::PEN_COLORS, custom: true },
            Opt::Size { key: "size", label: "Stroke", min: 1., max: 40., step: 1., default: 3., stepper: false },
            Opt::Choice { key: "line", label: "Line", choices: SOLID_DASHED },
            Opt::Toggle { key: "pressure", label: "Pressure", default: true },
            Opt::Size { key: "stabilization", label: "Stabilization", min: 0., max: 10., step: 1., default: 2., stepper: false },
        ],
    },
    ToolDef {
        id: "highlighter",
        label: "Highlighter",
        icon: Icon::Highlighter,
        hotkey: Some("H"),
        session: None,
        options: &[
            Opt::Color { key: "color", label: "Color", palette: sample::HIGHLIGHT_COLORS, custom: true },
            Opt::Size { key: "size", label: "Stroke", min: 12., max: 60., step: 2., default: 24., stepper: false },
            Opt::Size { key: "stabilization", label: "Stabilization", min: 0., max: 10., step: 1., default: 2., stepper: false },
        ],
    },
    ToolDef {
        id: "eraser",
        label: "Eraser",
        icon: Icon::Eraser,
        hotkey: Some("E"),
        session: None,
        options: &[
            Opt::Choice { key: "mode", label: "Mode", choices: ERASER_MODES },
            Opt::Toggle { key: "grow", label: "Grow when scrubbing", default: false },
            Opt::Size { key: "size", label: "Size", min: 1., max: 60., step: 1., default: 12., stepper: false },
        ],
    },
    ToolDef {
        id: "text",
        label: "Text",
        icon: Icon::Type,
        hotkey: Some("T"),
        session: Some(Tool::Text),
        options: &[
            Opt::Font { key: "font", label: "Font" },
            Opt::Color { key: "color", label: "Color", palette: sample::TEXT_COLORS, custom: true },
            Opt::Size { key: "font-size", label: "Font Size", min: 12., max: 72., step: 2., default: 20., stepper: true },
        ],
    },
    ToolDef { id: "latex", label: "LaTeX", icon: Icon::Sigma, hotkey: None, session: Some(Tool::Latex), options: &[] },
    ToolDef { id: "page", label: "Page", icon: Icon::FileText, hotkey: None, session: Some(Tool::Page), options: &[] },
    ToolDef {
        id: "flag",
        label: "Flag",
        icon: Icon::Flag,
        hotkey: Some("B"),
        session: None,
        options: &[Opt::Flag { key: "type", label: "Flag" }],
    },
];

pub fn index_of(tool: Tool) -> usize {
    TOOLS.iter().position(|t| t.session == Some(tool)).unwrap_or(0)
}
