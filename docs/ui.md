# UI

The app's chrome: a port of the Tauri app's UI (`../myelin`) with no app functionality behind it. Read `architecture.md` and `CLAUDE.md` first; their rules (crate boundaries, comments, tests, lazy senior dev mode) hold here.

## Scope and behaviour

- Ported: shell (tab bar, sidebar, panes), home, canvas chrome, settings, library/explorer, command palette, dialogs. Not ported: graph, flags, onboarding, CSV/image viewers.
- Home is one button, "Open test canvas", which opens a blank unsaved canvas (`editor::CanvasView`).
- Buttons do nothing, except:
  - triggers open their menu, popover, dialog, sheet or palette;
  - navigation between ported screens (tabs, the sidebar's Settings and Library entries, back);
  - canvas tool buttons set `Session`'s tool (Pen, Select, Text, LaTeX, Page);
  - Appearance > Theme switches the theme (light, dark, system).
- Controls keep local visual state (a switch flips, a segment selects, an input takes text) and change nothing else.
- Content-heavy views show static sample data from `client/src/sample.rs`: notes, folders, tags, tabs, recents, versions, search results. Make it big enough to load-test (hundreds of tree rows).
- Copy, layout, spacing, icons and ordering follow the Tauri source. When in doubt, read the `.tsx` and match it. The one intended visual change is the "Myelin, refined" component look (below).

## Crates

- `ui`: theme, layout classes, fonts, icons, overlays, every reusable component. No screens.
- `client`: app root, shell, home, settings, library, command palette, app dialogs, sample data, automation.
- `editor`: canvas chrome (title bar, toolbar, preset toolbar, tool options, status bar, selection toolbar, search, chrome menu, chips, insert/embed popovers) under `editor/src/chrome/`, in an entity separate from `CanvasView`, so chrome hover and menus never re-render the canvas and canvas frames never rebuild the chrome.

## Theme

A theme is data: `Tokens` (palette, fonts, type scale, radii, spacing, shadows) plus `Recipes`, one per component, made of plain values and shape enums. Another theme can therefore change fonts, border widths and styles, hard vs soft shadows, the active-item mark, switch and field shapes, toast style and label casing, not just colours. The three redesigns on the "Myelin Re-imagined" canvas (Field Notebook, Synapse, Pencil Case) must all be expressible as values of these types. Only Myelin light and dark ship.

- `ui::theme::Theme { name, tokens, recipes }`, held as a gpui global `Arc<Theme>`. Read it with `Theme::get(cx)`. Switching sets the global and refreshes windows. Light and dark are two `Theme` values built in `ui/src/theme/myelin.rs`.
- Building blocks: `Surface { fill: Fill (solid or vertical gradient), border: Stroke { width, style: Solid | Dashed, color }, radius, shadows }`, `TextStyle { family, size, weight, italic, upper, color }`, `States<T> { rest, hover, active, focus, disabled, selected }`, plus enums for structural choices (`Mark::{Fill, Segment, Underline}`, `Thumb::{Circle, Capsule, Square}`, `Field::{Filled, Boxed, Underline}`, `Elevation` as shadow lists, hard offsets allowed).
- Components read only the theme. No hex colours, font names or magic pixel sizes in components or screens. Screens compose `ui` components and use `tokens.space` and `tokens.radius` for layout.
- When a screen needs a look no component has, add or extend a component in `ui`. Never style it ad hoc in the screen.

### Myelin refined (the shipped look)

Palette, fonts and dark values come from `../myelin/packages/ui/theme.css` and `../myelin/src/styles/foundations.css`. Fonts: Hanken Grotesk (UI), Newsreader (headings and dialog titles only), JetBrains Mono (labels, shortcuts, code). The approved component board is in the Myelin Re-imagined canvas, at `D-Components`: <https://claude.ai/artifact/EYzZ6vpX7J8Z98YYMfhrLh#artboard-D-Components>. Its HTML is in `docs/ui-refined.html`; match it exactly:

- Active marker everywhere is the myelin segment, a 3x14 px capsule (`#1abd84` beside menu rows, 12x3 mint `#6ffbbe` under the active tool; red `#ef4444` on error toasts).
- Primary button: navy gradient `#2a3a50`→`#1c2738`, radius 10, a 14% white inset top highlight, a 1px `#0e1520` bottom edge and soft drop. Outline: white with a 1px `#d5dae0` border and a 1px bottom edge. Secondary `#e8ecf0`. Ghost is transparent. Destructive is `#8a2a2a` on `#f7e6e4`. Link has a 3px mint underline.
- Menus: white, 1px `#e3e7eb`, radius 12, elevated shadow `0 18 40 -24 rgba(28,39,56,.32)`, 5px padding, item radius 8, mono uppercase section labels, right-aligned mono shortcuts.
- Switch: pill track (navy on, `#cdd3da` off) with a 22x16 capsule thumb (mint on, white off).
- Field: filled `#eef1f4` and borderless at rest; on focus white with a 1px navy border and a 3px mint halo at 45%.
- Segmented: `#e8ecf0` track, raised white chip for the selected option.
- Tooltip: navy, 12px, shortcut keys in mono mint.
- Toast: white card, segment marker, optional action.
- Dialog: radius 16, Newsreader title.

## Component API

- Components are `RenderOnce` builders: `Button::new("id", "Label").variant(Variant::Outline).icon(Icon::Plus).on_click(..)`. Every interactive one takes a dotted `id` and a label (the accessible name) first.
- Values live in the component, not the caller: a switch, checkbox, radio group, segmented control, tabs and slider keep their value in window state keyed by `id` (`window.use_keyed_state`), starting from `.checked(..)`/`.selected(..)`/`.value(..)`. Pass `.on_change(f)` to take over: the component then shows the value you give it and calls `f` instead of storing it.
- Text inputs keep their text in `gpui_elements::editable_text::EditableTextState` keyed by `id`; read it with `EditableTextState::use_keyed(id, window, cx)`.
- Popups are opened from handlers through `ui::overlay` (`Menu::open_below`, `Dialog::open`, `Sheet::open`, `overlay::toast`); `Menu::dropdown(trigger, window, cx)`, `Popover::trigger(..)` and `Menu::context(target)` wire a trigger for you. The app root calls `Layout::update(window, cx)` and renders `OverlayHost::install(window, cx)` as its last child.
- Tooltips are gpui's own hover tooltips, styled by the theme and skipped under `Layout::touch()`; icon-only buttons show their label.
- `ui::gallery::Gallery` shows everything; run it with `MYELIN_SCREEN=gallery` (`MYELIN_THEME=dark`, `MYELIN_OPEN=menu,dialog,alert,sheet,toast`, `MYELIN_SIZE=WxH`).

## Layout and devices

Must pass: macOS and Windows desktop, iPad, Android tablets, web (wasm). Phones must work reasonably but need not be polished.

- `ui::Layout { width: Compact | Regular | Wide, input: Pointer | Touch }`, computed once per frame at the app root from the viewport and platform: Compact below 768 px (the Tauri sidebar breakpoint), Wide from 1200 px. Read it with `Layout::get(cx)`; don't re-derive it. Use `container_query` only for a component that adapts to its own box.
- Touch is the iOS and Android builds (web and desktop: Pointer). Touch raises hit targets to 44 px through `tokens.space`, and tooltips only show under Pointer.
- Wide and Regular: persistent resizable sidebar. Compact: the sidebar is an overlay drawer, popovers and menus become bottom sheets, and toolbars wrap or collapse to the tool shelf.
- Safe areas and the soft keyboard come from `mobl_adapter::insets`, applied once by the shell.

## Overlays

One overlay stack per window, in `ui`, renders popups over everything (`deferred` plus `anchored`): menus with submenus, popovers, dialogs, sheets, tooltips and toasts. Escape closes the top one; clicking outside closes non-modal ones. Menus and lists navigate with arrow keys, Enter and Home/End. Focus returns to the trigger on close.

## Accessibility and automation

- Every interactive component takes a required `id` and label. The id is both the gpui `ElementId` and the `accessibility_id`; the component sets the right AccessKit role, label, toggled, selected and expanded state. Icon-only buttons need the label. Decorative elements are `aria_hidden`.
- Ids are stable, lowercase and dotted: `<screen>.<area>.<item>`, for example `shell.tabbar.new-tab`, `canvas.toolbar.tool.pen`, `settings.appearance.theme.dark`. Menu items are `<menu id>.<item>`. Sample-data rows use their sample id.
- `client`'s `automation` feature (debug builds, desktop only) serves an MCP endpoint at `127.0.0.1:3847/mcp` (override the port with `MYELIN_AUTOMATION_PORT`). Tools: `ui_tree`, `ui_click`, `ui_focus`, `ui_type`, `ui_key`, `ui_resize`, `ui_theme`, `ui_screenshot`, `frame_stats`. Clicks go through `Window::perform_a11y_action`, so they hit the real handlers.
- `client/tests` opens each screen headless (`HeadlessAppContext`) at 390x844, 820x1180, 1180x820 and 1440x900, opens each menu by id, checks it appears in the a11y tree, and writes screenshots to `target/ui-shots/`. These are structure checks only; behaviour tests stay on `core` and `Session`.

## Performance

The floor is 60 fps at all times on an iPad (7th gen) (A10 Fusion, 3 GB RAM, 2160x1620): no frame over 16.7 ms on device, canvas included, while drawing, scrolling, opening menus and animating. The A10 is several times slower than this Mac, so the Mac proxy budget is p95 under 4 ms and max under 8 ms (release build). Aim below both.

- Memory is part of the budget on that device: bounded glyph atlases, textures and caches, no per-frame growth.
- In debug builds, iOS and Android log `frame_stats` (p50/p95/max) to the device console every 5 s, so device runs are measurable without the MCP bridge.

- An idle window renders no frames. Hover uses gpui style refinements (`.hover`, `.active`), not entity state plus `notify`.
- Notify only the entity that changed. Chrome and screens are separate entities from `CanvasView`.
- Lists past ~50 rows use `uniform_list` or `list`. Labels are `&'static str` or `SharedString`; no formatting or allocation per frame for static content.
- Theme reads borrow the `Arc`; never clone recipes per element.
- `frame_stats` reports p50/p95/max over the last 240 frames, and the stress test (sidebar full, all menus open, drawing) fails at p95 ≥ 4 ms or max ≥ 8 ms.

## Motion

Animation makes the app feel fluid, never the focus. Use short eases (120–180 ms, ease-out) for: menus, popovers and tooltips (fade and 4 px slide or 0.97 scale in), sheets and the drawer (slide), dialogs (fade and scale), switch thumbs, the segment marker moving between tools and tabs, and toast enter and exit. No looping or decorative motion, no bounce, nothing on hover except colour. Motion lives in `ui` (`tokens.motion` durations, so a theme can change or remove it) and stops scheduling frames when it finishes, so an idle window stays idle.
