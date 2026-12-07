use std::path::PathBuf;
use std::time::{Duration, Instant};

use iced::event::{self, Event};
use iced::keyboard::{self, Key, Modifiers, key::Code, key::Named, key::Physical};
use iced::mouse;
use iced::widget::canvas::{self, Canvas, Geometry, Program};
use iced::widget::image as iced_image;
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, mouse_area, opaque, row, stack,
    text,
};
use iced::{
    Background, Border, Color, Element, Length, Padding, Point, Rectangle, Renderer, Size,
    Subscription, Task, Theme, window,
};
use klar_img_core::{Command, DecodedImage, FitMode, SUPPORTED_EXTENSIONS, Viewer, decode_file};

const ICON_RGBA_64: &[u8] = include_bytes!("../assets/klar-img-64.rgba");
const MULTI_CLICK_MS: u64 = 400;

// Shared Klarware dark palette
const BG_CANVAS: Color = Color::from_rgb(0.118, 0.122, 0.133); // #1E1F22
const BG_CHROME: Color = Color::from_rgb(0.149, 0.153, 0.169); // #26272B
const BG_MENU: Color = Color::from_rgb(0.169, 0.176, 0.192); // #2B2D31
const BG_HOVER: Color = Color::from_rgb(0.235, 0.251, 0.286); // #3C4049
const BORDER_SUBTLE: Color = Color::from_rgb(0.220, 0.231, 0.255); // #383B41
const BORDER_MENU: Color = Color::from_rgb(0.290, 0.306, 0.341); // #4A4E57
const FG_TEXT: Color = Color::from_rgb(0.902, 0.906, 0.918); // #E6E7EA
const FG_MUTED: Color = Color::from_rgb(0.600, 0.620, 0.667); // #999EAA

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuKind {
    File,
    View,
}

#[derive(Debug, Clone)]
enum Message {
    KeyEvent {
        key: Key,
        modified_key: Key,
        physical_key: Physical,
        modifiers: Modifiers,
    },
    FileDropped(PathBuf),
    ToggleMenu(MenuKind),
    HoverMenu(MenuKind),
    CloseMenu,
    OpenFile,
    OpenDialogFinished(Option<PathBuf>),
    LoadFinished {
        req_id: u64,
        gallery_idx: Option<usize>,
        result: Result<DecodedImage, String>,
    },
    ExitApp,
    Apply(Command),
    ZoomIn,
    ZoomOut,
    ToggleFitActual,
    ToggleCheckerboard,
    ViewportResized(Size),
}

struct GuiApp {
    viewer: Viewer,
    cached_version: u64,
    cached_handle: Option<iced_image::Handle>,
    viewport_size: Size,
    show_checkerboard: bool,
    open_menu: Option<MenuKind>,
    dialog_open: bool,
    load_gen: u64,
    status_msg: String,
}

impl GuiApp {
    fn new(viewer: Viewer) -> Self {
        let mut app = Self {
            viewer,
            cached_version: 0,
            cached_handle: None,
            viewport_size: Size::new(960.0, 640.0),
            show_checkerboard: true,
            open_menu: None,
            dialog_open: false,
            load_gen: 0,
            status_msg: String::new(),
        };
        app.sync_image_handle();
        app
    }

    fn spawn_decode_path(&mut self, path: PathBuf) -> Task<Message> {
        self.load_gen = self.load_gen.wrapping_add(1);
        let req_id = self.load_gen;
        self.status_msg = "Loading...".to_owned();
        Task::perform(
            async move {
                decode_file(&path).map_err(|e| format!("Cannot open {}: {e}", path.display()))
            },
            move |result| Message::LoadFinished {
                req_id,
                gallery_idx: None,
                result,
            },
        )
    }

    fn sync_image_handle(&mut self) {
        let ver = self.viewer.transform_version();
        if self.cached_version == ver && self.cached_handle.is_some() {
            return;
        }
        self.cached_version = ver;
        self.cached_handle = self
            .viewer
            .transformed_rgba()
            .map(|(w, h, rgba)| iced_image::Handle::from_rgba(w, h, rgba));
    }

    fn canvas_size(&self) -> (f32, f32) {
        (
            self.viewport_size.width.max(1.0),
            (self.viewport_size.height - 52.0).max(1.0),
        )
    }

    fn current_effective_zoom(&self) -> f32 {
        let (cw, ch) = self.canvas_size();
        self.viewer.effective_zoom(cw, ch)
    }

    fn title(&self) -> String {
        match self
            .viewer
            .path()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
        {
            Some(name) => format!("{name} — Klar Img"),
            None => "Klar Img".to_owned(),
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match &message {
            Message::ToggleMenu(_)
            | Message::HoverMenu(_)
            | Message::CloseMenu
            | Message::ViewportResized(_)
            | Message::KeyEvent { .. } => {}
            _ => {
                self.open_menu = None;
                self.status_msg.clear();
            }
        }

        match message {
            Message::ToggleMenu(kind) => {
                self.open_menu = if self.open_menu == Some(kind) {
                    None
                } else {
                    Some(kind)
                };
            }
            Message::HoverMenu(kind) => {
                if self.open_menu.is_some() {
                    self.open_menu = Some(kind);
                }
            }
            Message::CloseMenu => {
                self.open_menu = None;
            }
            Message::ViewportResized(size) => {
                self.viewport_size = size;
            }
            Message::OpenFile => {
                if self.dialog_open {
                    return Task::none();
                }
                self.dialog_open = true;
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .add_filter("Images", SUPPORTED_EXTENSIONS)
                            .pick_file()
                            .await
                            .map(|h| h.path().to_path_buf())
                    },
                    Message::OpenDialogFinished,
                );
            }
            Message::OpenDialogFinished(opt_path) => {
                self.dialog_open = false;
                if let Some(path) = opt_path {
                    return self.spawn_decode_path(path);
                }
            }
            Message::FileDropped(path) => {
                return self.spawn_decode_path(path);
            }
            Message::LoadFinished {
                req_id,
                gallery_idx,
                result,
            } => {
                if req_id != self.load_gen {
                    return Task::none();
                }
                match result {
                    Ok(decoded) => {
                        self.viewer.load_decoded(decoded, gallery_idx);
                        self.sync_image_handle();
                    }
                    Err(e) => {
                        self.status_msg = e;
                    }
                }
            }
            Message::ExitApp => return fast_exit(),
            Message::Apply(cmd) => {
                if matches!(
                    cmd,
                    Command::NextImage
                        | Command::PrevImage
                        | Command::FirstImage
                        | Command::LastImage
                ) {
                    let candidates = self.viewer.gallery_candidates(cmd);
                    if !candidates.is_empty() {
                        self.load_gen = self.load_gen.wrapping_add(1);
                        let req_id = self.load_gen;
                        self.status_msg = "Loading...".to_owned();
                        return Task::perform(
                            async move {
                                let mut last_err = None;
                                for (idx, path) in candidates {
                                    match decode_file(&path) {
                                        Ok(decoded) => return (Some(idx), Ok(decoded)),
                                        Err(e) => last_err = Some(format!("Error: {e}")),
                                    }
                                }
                                (
                                    None,
                                    Err(last_err.unwrap_or_else(|| "No readable images".to_owned())),
                                )
                            },
                            move |(gallery_idx, result)| Message::LoadFinished {
                                req_id,
                                gallery_idx,
                                result,
                            },
                        );
                    }
                    return Task::none();
                }
                if let Err(e) = self.viewer.apply(cmd) {
                    self.status_msg = format!("Error: {e}");
                }
                self.sync_image_handle();
            }
            Message::ZoomIn => {
                let current_zoom = self.current_effective_zoom();
                let _ = self.viewer.apply(Command::ZoomBy {
                    factor: 1.25,
                    current_zoom,
                });
            }
            Message::ZoomOut => {
                let current_zoom = self.current_effective_zoom();
                let _ = self.viewer.apply(Command::ZoomBy {
                    factor: 1.0 / 1.25,
                    current_zoom,
                });
            }
            Message::ToggleFitActual => {
                let cmd = if self.viewer.fit_mode() == FitMode::FitToWindow {
                    Command::ActualSize
                } else {
                    Command::FitToWindow
                };
                let _ = self.viewer.apply(cmd);
            }
            Message::ToggleCheckerboard => {
                self.show_checkerboard = !self.show_checkerboard;
            }
            Message::KeyEvent {
                key,
                modified_key,
                physical_key,
                modifiers,
            } => {
                return self.handle_key(key, modified_key, physical_key, modifiers);
            }
        }
        Task::none()
    }

    fn handle_key(
        &mut self,
        key: Key,
        modified_key: Key,
        physical_key: Physical,
        modifiers: Modifiers,
    ) -> Task<Message> {
        let cmd_mod = modifiers.command();
        let shift = modifiers.shift();
        let alt = modifiers.alt();

        let logical_char = |k: &Key| -> Option<char> {
            let Key::Character(s) = k else {
                return None;
            };
            let mut chars = s.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            if ('\x01'..='\x1a').contains(&ch) {
                Some(((ch as u8) - 1 + b'a') as char)
            } else {
                Some(ch.to_ascii_lowercase())
            }
        };

        let is_char = |target: char| -> bool {
            let t = target.to_ascii_lowercase();
            if cmd_mod || alt {
                logical_char(&key) == Some(t) || logical_char(&modified_key) == Some(t)
            } else {
                logical_char(&modified_key).or_else(|| logical_char(&key)) == Some(t)
            }
        };

        if alt && !cmd_mod {
            if is_char('f') {
                return self.update(Message::ToggleMenu(MenuKind::File));
            }
            if is_char('v') {
                return self.update(Message::ToggleMenu(MenuKind::View));
            }
        }

        if cmd_mod && !alt {
            if is_char('o') {
                return self.update(Message::OpenFile);
            }
            if is_char('q') {
                return self.update(Message::ExitApp);
            }
            if is_char('0') || matches!(physical_key, Physical::Code(Code::Numpad0)) {
                return self.update(Message::Apply(Command::FitToWindow));
            }
            if is_char('+')
                || is_char('=')
                || matches!(physical_key, Physical::Code(Code::NumpadAdd))
            {
                return self.update(Message::ZoomIn);
            }
            if is_char('-') || matches!(physical_key, Physical::Code(Code::NumpadSubtract)) {
                return self.update(Message::ZoomOut);
            }
        }

        if !cmd_mod && !alt {
            match key {
                Key::Named(Named::Escape) => {
                    if self.open_menu.is_some() {
                        self.open_menu = None;
                    } else {
                        return self.update(Message::Apply(Command::FitToWindow));
                    }
                }
                Key::Named(Named::ArrowRight | Named::Space | Named::PageDown) => {
                    return self.update(Message::Apply(Command::NextImage));
                }
                Key::Named(Named::ArrowLeft | Named::Backspace | Named::PageUp) => {
                    return self.update(Message::Apply(Command::PrevImage));
                }
                Key::Named(Named::Home) => {
                    return self.update(Message::Apply(Command::FirstImage));
                }
                Key::Named(Named::End) => {
                    return self.update(Message::Apply(Command::LastImage));
                }
                _ => {
                    if is_char('+')
                        || is_char('=')
                        || matches!(physical_key, Physical::Code(Code::NumpadAdd))
                    {
                        return self.update(Message::ZoomIn);
                    }
                    if is_char('-') || matches!(physical_key, Physical::Code(Code::NumpadSubtract))
                    {
                        return self.update(Message::ZoomOut);
                    }
                    if is_char('0') || is_char('f') {
                        return self.update(Message::Apply(Command::FitToWindow));
                    }
                    if is_char('1') {
                        return self.update(Message::Apply(Command::ActualSize));
                    }
                    if is_char('r') {
                        let cmd = if shift {
                            Command::RotateCcw
                        } else {
                            Command::RotateCw
                        };
                        return self.update(Message::Apply(cmd));
                    }
                    if is_char('h') {
                        return self.update(Message::Apply(Command::FlipHorizontal));
                    }
                    if is_char('v') {
                        return self.update(Message::Apply(Command::FlipVertical));
                    }
                    if is_char('b') {
                        return self.update(Message::ToggleCheckerboard);
                    }
                }
            }
        }

        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        let events = event::listen_with(|evt, _status, _id| match evt {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                physical_key,
                modifiers,
                ..
            }) => Some(Message::KeyEvent {
                key,
                modified_key,
                physical_key,
                modifiers,
            }),
            Event::Window(window::Event::FileDropped(path)) => Some(Message::FileDropped(path)),
            Event::Window(window::Event::Opened { size, .. })
            | Event::Window(window::Event::Resized(size)) => Some(Message::ViewportResized(size)),
            _ => None,
        });
        let close = window::close_requests().map(|_| Message::ExitApp);
        Subscription::batch([events, close])
    }

    fn menu_bar_button(&self, label: &'static str, kind: MenuKind) -> Element<'_, Message> {
        let active = self.open_menu == Some(kind);
        let btn = button(text(label).size(12))
            .padding([3, 10])
            .style(move |_theme, status| {
                let bg = if active {
                    BG_HOVER
                } else {
                    match status {
                        button::Status::Hovered | button::Status::Pressed => BG_HOVER,
                        _ => Color::TRANSPARENT,
                    }
                };
                button::Style {
                    background: Some(Background::Color(bg)),
                    text_color: FG_TEXT,
                    border: Border::default(),
                    ..button::Style::default()
                }
            })
            .on_press(Message::ToggleMenu(kind));

        mouse_area(btn).on_enter(Message::HoverMenu(kind)).into()
    }

    fn menu_dropdown(&self, kind: MenuKind) -> Element<'_, Message> {
        let (left_offset, items): (f32, Vec<Element<'_, Message>>) = match kind {
            MenuKind::File => (
                4.0,
                vec![
                    menu_item("Open...", "Ctrl+O", Message::OpenFile),
                    menu_divider(),
                    menu_item("Next Image", "Right", Message::Apply(Command::NextImage)),
                    menu_item("Previous Image", "Left", Message::Apply(Command::PrevImage)),
                    menu_divider(),
                    menu_item("Exit", "Ctrl+Q", Message::ExitApp),
                ],
            ),
            MenuKind::View => (
                44.0,
                vec![
                    menu_item(
                        "Fit to Window",
                        "0 / Esc",
                        Message::Apply(Command::FitToWindow),
                    ),
                    menu_item(
                        "Actual Size (100%)",
                        "1",
                        Message::Apply(Command::ActualSize),
                    ),
                    menu_item("Zoom In", "+", Message::ZoomIn),
                    menu_item("Zoom Out", "-", Message::ZoomOut),
                    menu_divider(),
                    menu_item("Rotate Right 90°", "R", Message::Apply(Command::RotateCw)),
                    menu_item(
                        "Rotate Left 90°",
                        "Shift+R",
                        Message::Apply(Command::RotateCcw),
                    ),
                    menu_item(
                        "Flip Horizontal",
                        "H",
                        Message::Apply(Command::FlipHorizontal),
                    ),
                    menu_item("Flip Vertical", "V", Message::Apply(Command::FlipVertical)),
                    menu_divider(),
                    menu_item(
                        if self.show_checkerboard {
                            "✓ Transparency Grid"
                        } else {
                            "   Transparency Grid"
                        },
                        "B",
                        Message::ToggleCheckerboard,
                    ),
                    menu_item("Reset View", "", Message::Apply(Command::ResetView)),
                ],
            ),
        };

        let panel = container(column(items).spacing(1))
            .width(Length::Fixed(225.0))
            .padding(Padding::from([4, 4]))
            .style(|_theme| container::Style {
                background: Some(Background::Color(BG_MENU)),
                border: Border {
                    color: BORDER_MENU,
                    width: 1.0,
                    radius: 3.0.into(),
                },
                ..container::Style::default()
            });

        let backdrop = mouse_area(
            container(horizontal_space())
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .on_press(Message::CloseMenu);

        let positioned = container(opaque(panel))
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: left_offset,
            })
            .width(Length::Fill)
            .height(Length::Fill);

        stack![backdrop, positioned].into()
    }

    fn view(&self) -> Element<'_, Message> {
        let menu_bar = container(
            row![
                self.menu_bar_button("File", MenuKind::File),
                self.menu_bar_button("View", MenuKind::View),
                horizontal_space(),
                text(&self.status_msg).size(11).color(FG_MUTED),
            ]
            .spacing(2)
            .padding([2, 6]),
        )
        .width(Length::Fill)
        .style(|_theme| container::Style {
            background: Some(Background::Color(BG_CHROME)),
            border: Border {
                color: BORDER_SUBTLE,
                width: 0.0,
                radius: 0.0.into(),
            },
            ..container::Style::default()
        });

        let canvas_view = Canvas::new(ImageCanvas {
            viewer: &self.viewer,
            handle: self.cached_handle.as_ref(),
            show_checkerboard: self.show_checkerboard,
        })
        .width(Length::Fill)
        .height(Length::Fill);

        let body: Element<'_, Message> = if let Some(kind) = self.open_menu {
            stack![canvas_view, self.menu_dropdown(kind)].into()
        } else {
            canvas_view.into()
        };

        let left_status = match self.viewer.current() {
            Some(img) => {
                let name = img
                    .path
                    .as_deref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Image".to_owned());
                if let Some((idx, total)) = self.viewer.gallery_position() {
                    format!("{name}   ({idx} / {total})")
                } else {
                    name
                }
            }
            None => "Open an image (Ctrl+O) or drop an image file onto this window".to_owned(),
        };

        let right_status = if let Some(img) = self.viewer.current() {
            let (dw, dh) = self
                .viewer
                .display_dimensions()
                .unwrap_or((img.width, img.height));
            let zoom_pct = (self.current_effective_zoom() * 100.0).round() as u32;
            let rot = self.viewer.rotation().degrees();
            let rot_str = if rot > 0 {
                format!("{rot}°   |   ")
            } else {
                String::new()
            };
            format!(
                "{dw} × {dh}   |   {}   |   {}   |   {rot_str}{zoom_pct}%",
                img.format.label(),
                format_bytes(img.byte_len),
            )
        } else {
            String::new()
        };

        let status_bar = container(
            row![
                text(left_status).size(11).color(FG_MUTED),
                horizontal_space(),
                text(right_status).size(11).color(FG_MUTED),
            ]
            .padding([3, 10]),
        )
        .width(Length::Fill)
        .style(|_theme| container::Style {
            background: Some(Background::Color(BG_CHROME)),
            ..container::Style::default()
        });

        column![
            menu_bar,
            horizontal_rule(1),
            body,
            horizontal_rule(1),
            status_bar
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn menu_item<'a>(label: &'a str, shortcut: &'a str, msg: Message) -> Element<'a, Message> {
    button(
        row![
            text(label).size(12).color(FG_TEXT),
            horizontal_space(),
            text(shortcut).size(11).color(FG_MUTED),
        ]
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([4, 10])
    .style(|_theme, status| {
        let bg = match status {
            button::Status::Hovered | button::Status::Pressed => BG_HOVER,
            _ => Color::TRANSPARENT,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: FG_TEXT,
            border: Border {
                radius: 2.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        }
    })
    .on_press(msg)
    .into()
}

fn menu_divider<'a>() -> Element<'a, Message> {
    container(horizontal_rule(1)).padding([3, 6]).into()
}

#[derive(Default)]
struct CanvasState {
    dragging_from: Option<Point>,
    last_click: Option<(Instant, Point)>,
}

struct ImageCanvas<'a> {
    viewer: &'a Viewer,
    handle: Option<&'a iced_image::Handle>,
    show_checkerboard: bool,
}

impl<'a> Program<Message> for ImageCanvas<'a> {
    type State = CanvasState;

    fn update(
        &self,
        state: &mut Self::State,
        event: canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (canvas::event::Status, Option<Message>) {
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    let now = Instant::now();
                    if let Some((prev_t, prev_p)) = state.last_click
                        && now.duration_since(prev_t) <= Duration::from_millis(MULTI_CLICK_MS)
                        && (pos.x - prev_p.x).abs() <= 6.0
                        && (pos.y - prev_p.y).abs() <= 6.0
                    {
                        state.last_click = None;
                        state.dragging_from = None;
                        return (
                            canvas::event::Status::Captured,
                            Some(Message::ToggleFitActual),
                        );
                    }
                    state.last_click = Some((now, pos));
                    state.dragging_from = Some(pos);
                    return (canvas::event::Status::Captured, None);
                }
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(prev) = state.dragging_from
                    && let Some(abs_pos) = cursor.position()
                {
                    let pos = Point::new(abs_pos.x - bounds.x, abs_pos.y - bounds.y);
                    state.dragging_from = Some(pos);
                    let dx = pos.x - prev.x;
                    let dy = pos.y - prev.y;
                    if dx.abs() > 0.0 || dy.abs() > 0.0 {
                        return (
                            canvas::event::Status::Captured,
                            Some(Message::Apply(Command::Pan { dx, dy })),
                        );
                    }
                }
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.dragging_from.take().is_some() {
                    return (canvas::event::Status::Captured, None);
                }
            }
            canvas::Event::Mouse(mouse::Event::WheelScrolled { delta })
                if cursor.is_over(bounds) =>
            {
                let dy = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => y,
                    mouse::ScrollDelta::Pixels { y, .. } => y / 40.0,
                };
                if dy.abs() > 0.0 {
                    let factor = if dy > 0.0 { 1.15 } else { 1.0 / 1.15 };
                    let current_zoom = self.viewer.effective_zoom(bounds.width, bounds.height);
                    return (
                        canvas::event::Status::Captured,
                        Some(Message::Apply(Command::ZoomBy {
                            factor,
                            current_zoom,
                        })),
                    );
                }
            }
            _ => {}
        }
        (canvas::event::Status::Ignored, None)
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), BG_CANVAS);

        let (Some(handle), Some((iw, ih))) = (self.handle, self.viewer.display_dimensions()) else {
            return vec![frame.into_geometry()];
        };

        let zoom = self.viewer.effective_zoom(bounds.width, bounds.height);
        let draw_w = iw as f32 * zoom;
        let draw_h = ih as f32 * zoom;
        let (pan_x, pan_y) = self.viewer.pan();
        let x = (bounds.width - draw_w) * 0.5 + pan_x;
        let y = (bounds.height - draw_h) * 0.5 + pan_y;
        let img_rect = Rectangle::new(Point::new(x, y), Size::new(draw_w, draw_h));

        let needs_checkerboard = self.show_checkerboard
            && self
                .viewer
                .current()
                .is_some_and(|img| img.has_transparency);

        if needs_checkerboard {
            let c1 = Color::from_rgb8(0x2A, 0x2C, 0x31);
            let c2 = Color::from_rgb8(0x20, 0x22, 0x26);
            let vis_x0 = img_rect.x.max(0.0);
            let vis_y0 = img_rect.y.max(0.0);
            let vis_x1 = (img_rect.x + img_rect.width).min(bounds.width);
            let vis_y1 = (img_rect.y + img_rect.height).min(bounds.height);
            if vis_x1 > vis_x0 && vis_y1 > vis_y0 {
                // Fill base once with c2, then only draw alternating c1 cells (half the geometry)
                frame.fill_rectangle(
                    Point::new(vis_x0, vis_y0),
                    Size::new(vis_x1 - vis_x0, vis_y1 - vis_y0),
                    c2,
                );
                // Use a stable viewport-tier cell size (never depends on clipped vis_area)
                // so checkerboard squares do not swim while panning past viewport edges.
                let cell = if bounds.width.max(bounds.height) > 2000.0 {
                    32.0
                } else {
                    20.0
                };
                let start_col = ((vis_x0 - img_rect.x) / cell).floor().max(0.0) as usize;
                let end_col = ((vis_x1 - img_rect.x) / cell).ceil().max(0.0) as usize;
                let start_row = ((vis_y0 - img_rect.y) / cell).floor().max(0.0) as usize;
                let end_row = ((vis_y1 - img_rect.y) / cell).ceil().max(0.0) as usize;
                for r in start_row..end_row {
                    for c in start_col..end_col {
                        if !(r + c).is_multiple_of(2) {
                            continue;
                        }
                        let cx = (img_rect.x + c as f32 * cell).max(vis_x0);
                        let cy = (img_rect.y + r as f32 * cell).max(vis_y0);
                        let cw = (img_rect.x + (c + 1) as f32 * cell).min(vis_x1) - cx;
                        let ch = (img_rect.y + (r + 1) as f32 * cell).min(vis_y1) - cy;
                        if cw > 0.0 && ch > 0.0 {
                            frame.fill_rectangle(Point::new(cx, cy), Size::new(cw, ch), c1);
                        }
                    }
                }
            }
        }

        frame.draw_image(img_rect, handle);
        vec![frame.into_geometry()]
    }
}

/// Launch the cross-platform `iced` GUI frontend.
fn fast_exit() -> Task<Message> {
    #[cfg(not(test))]
    {
        klar_img_core::diag::info("clean exit");
        std::process::exit(0);
    }
    #[cfg(test)]
    iced::exit()
}

pub fn run(viewer: Viewer) -> iced::Result {
    let initial = GuiApp::new(viewer);
    let icon = window::icon::from_rgba(ICON_RGBA_64.to_vec(), 64, 64).ok();
    iced::application(GuiApp::title, GuiApp::update, GuiApp::view)
        .subscription(GuiApp::subscription)
        .theme(|_| Theme::Dark)
        .window(window::Settings {
            icon,
            exit_on_close_request: false,
            ..window::Settings::default()
        })
        .run_with(move || (initial, Task::none()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use klar_img_core::{DecodedImage, ImageFormat, Rotation};

    fn test_app() -> GuiApp {
        let img = DecodedImage {
            width: 4,
            height: 2,
            rgba: vec![255; 4 * 2 * 4],
            has_transparency: false,
            format: ImageFormat::Png,
            byte_len: 32,
            path: None,
        };
        GuiApp::new(Viewer::from_decoded(img))
    }

    #[test]
    fn keyboard_shortcuts_rotate_flip_and_toggle_zoom() {
        let mut app = test_app();
        // 'r' rotates 90 degrees clockwise
        let _ = app.update(Message::KeyEvent {
            key: Key::Character("r".into()),
            modified_key: Key::Character("r".into()),
            physical_key: Physical::Code(Code::KeyP), // Dvorak physical key
            modifiers: Modifiers::empty(),
        });
        assert_eq!(app.viewer.rotation(), Rotation::Deg90);

        // '1' switches to ActualSize
        let _ = app.update(Message::KeyEvent {
            key: Key::Character("1".into()),
            modified_key: Key::Character("1".into()),
            physical_key: Physical::Code(Code::Digit1),
            modifiers: Modifiers::empty(),
        });
        assert_eq!(app.viewer.fit_mode(), FitMode::ActualSize);

        // 'b' toggles checkerboard
        assert!(app.show_checkerboard);
        let _ = app.update(Message::KeyEvent {
            key: Key::Character("b".into()),
            modified_key: Key::Character("b".into()),
            physical_key: Physical::Code(Code::KeyX),
            modifiers: Modifiers::empty(),
        });
        assert!(!app.show_checkerboard);
    }

    #[test]
    fn zoom_starts_from_fit_to_window_and_actual_size_scales() {
        let img = DecodedImage {
            width: 2000,
            height: 1000,
            rgba: vec![0; 2000 * 1000 * 4],
            has_transparency: false,
            format: ImageFormat::Png,
            byte_len: 0,
            path: None,
        };
        let mut app = GuiApp::new(Viewer::from_decoded(img));
        // Canvas size will be 1000 x 1000 -> FitToWindow effective zoom = 0.50
        let _ = app.update(Message::ViewportResized(Size::new(1000.0, 1052.0)));
        assert!((app.current_effective_zoom() - 0.50).abs() < 1e-4);

        // ZoomIn from FitToWindow must scale 0.50 * 1.25 = 0.625 (not jump to 1.25!)
        let _ = app.update(Message::ZoomIn);
        assert!((app.current_effective_zoom() - 0.625).abs() < 1e-4);

        // Switch to ActualSize (1.0), then ZoomOut -> 0.80
        let _ = app.update(Message::Apply(Command::ActualSize));
        assert!((app.current_effective_zoom() - 1.0).abs() < 1e-4);
        let _ = app.update(Message::ZoomOut);
        assert!((app.current_effective_zoom() - 0.80).abs() < 1e-4);

        // Switch back to FitToWindow (0.50), then ZoomOut -> 0.40
        let _ = app.update(Message::Apply(Command::FitToWindow));
        let _ = app.update(Message::ZoomOut);
        assert!((app.current_effective_zoom() - 0.40).abs() < 1e-4);
    }

    #[test]
    fn menu_escape_and_alt_toggle_work_without_resetting_zoom() {
        let mut app = test_app();
        let _ = app.update(Message::Apply(Command::ActualSize));
        assert_eq!(app.viewer.fit_mode(), FitMode::ActualSize);

        // Alt+F opens File menu, Alt+F again toggles it closed
        let _ = app.update(Message::KeyEvent {
            key: Key::Character("f".into()),
            modified_key: Key::Character("f".into()),
            physical_key: Physical::Code(Code::KeyF),
            modifiers: Modifiers::ALT,
        });
        assert_eq!(app.open_menu, Some(MenuKind::File));

        // Esc closes only the menu, leaving ActualSize intact
        let _ = app.update(Message::KeyEvent {
            key: Key::Named(Named::Escape),
            modified_key: Key::Named(Named::Escape),
            physical_key: Physical::Code(Code::Escape),
            modifiers: Modifiers::empty(),
        });
        assert_eq!(app.open_menu, None);
        assert_eq!(app.viewer.fit_mode(), FitMode::ActualSize);
    }

    #[test]
    fn stale_async_load_is_ignored_and_matching_error_updates_status() {
        let mut app = test_app();
        app.load_gen = 5;

        // Stale req_id (4 != 5) must be ignored
        let _ = app.update(Message::LoadFinished {
            req_id: 4,
            gallery_idx: None,
            result: Err("stale error".to_owned()),
        });
        assert!(app.status_msg.is_empty());

        // Matching req_id (5) updates status message on error
        let _ = app.update(Message::LoadFinished {
            req_id: 5,
            gallery_idx: None,
            result: Err("Cannot open bad.png".to_owned()),
        });
        assert_eq!(app.status_msg, "Cannot open bad.png");
    }
}
