//! A standalone window that shows a booted iOS simulator through
//! `socode-sim-helper` (phase P1 in task.md): the framebuffer IOSurface
//! drawn by GPUI's `surface()` with rounded corners, zero-copy, and a touch
//! on every click or drag.
//!
//! ```text
//! xcrun simctl boot <udid>
//! cargo build --manifest-path crates/socode-gpui/Cargo.toml -p socode-emulator --bin socode-sim-helper
//! cargo run --manifest-path crates/socode-gpui/Cargo.toml -p socode-emulator --example sim_preview -- <udid>
//! ```
//!
//! Without a built `socode-sim-helper` beside it, the example starts itself
//! as the helper. Keys: `r` rotates the device (portrait and landscape
//! left), `t` turns the picture a quarter (renderer check), `h` home, `l`
//! lock, `a` app switcher, `k` kills the helper (the last frame stays,
//! marked disconnected), `q` quits. `--headless [seconds]` prints frame
//! counts instead of opening a window; `--tap x,y` taps once first;
//! `--rotate <orientation>` and `--button <name>` send one command first;
//! in the window, `--click u,v` clicks the shown screen at (u, v) through
//! GPUI's own mouse events after 2 s, and `--kill-after <seconds>` kills
//! the helper (scripted checks without a mouse);
//! `--snapshot <png>` draws the live frame with GPUI's Metal renderer,
//! headless (upright with rounded corners, and turned a quarter), into a
//! PNG.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("sim_preview runs only on macOS.");
}

#[cfg(target_os = "macos")]
fn main() {
    mac::main();
}

#[cfg(target_os = "macos")]
mod mac {
    use gpui::{
        div, prelude::*, px, rgb, rgba, size, App, Bounds, Context, FocusHandle, KeyDownEvent,
        MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, Point,
        SurfaceRotation, Window, WindowBounds, WindowOptions,
    };
    use socode_emulator::contract::FrameSource;
    use socode_emulator::ios::client::{find_helper, HelperProcess};
    use socode_emulator::ios::helper_ipc::{Command, TouchPhase};
    use std::process::ExitCode;
    use std::sync::mpsc;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    pub fn main() {
        let args: Vec<String> = std::env::args().collect();
        // Started as its own helper (no socode-sim-helper built).
        if matches!(args.get(1).map(String::as_str), Some("serve" | "probe")) {
            let code: ExitCode = socode_emulator::ios::serve::run(&args[1..]);
            std::process::exit(if code == ExitCode::SUCCESS { 0 } else { 1 });
        }
        let Some(udid) = args.get(1).filter(|a| !a.starts_with("--")).cloned() else {
            eprintln!("usage: sim_preview <udid> [--headless [seconds]] [--tap x,y]");
            std::process::exit(2);
        };
        let helper_path =
            find_helper().unwrap_or_else(|| std::env::current_exe().expect("own path"));
        println!("helper: {}", helper_path.display());
        let helper = match HelperProcess::spawn(&helper_path, &udid) {
            Ok(helper) => Arc::new(helper),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        };
        let _events = helper.on_event(|event| println!("event: {event:?}"));
        match helper.request(Command::Hello, Duration::from_secs(10)) {
            Ok(hello) => println!("hello: {hello}"),
            Err(error) => fail(&helper, error),
        }
        let started = Instant::now();
        let info = match helper.request(Command::StartCapture, Duration::from_secs(15)) {
            Ok(info) => info,
            Err(error) => fail(&helper, error),
        };
        println!("start_capture ({:?}): {info}", started.elapsed());
        let width = info["width"].as_f64().unwrap_or(1206.0);
        let height = info["height"].as_f64().unwrap_or(2622.0);

        if let Some(at) = args.iter().position(|a| a == "--rotate") {
            let orientation = args.get(at + 1).expect("--rotate <orientation>").clone();
            let result = helper.request(
                Command::Rotate {
                    orientation: orientation.clone(),
                },
                Duration::from_secs(5),
            );
            println!("rotate {orientation}: {result:?}");
            std::thread::sleep(Duration::from_millis(1500));
            println!(
                "after rotating: {:?}",
                helper.frames().latest().map(|f| f.buffer)
            );
        }
        if let Some(at) = args.iter().position(|a| a == "--button") {
            let name = args.get(at + 1).expect("--button <name>").clone();
            let result = helper.request(
                Command::Button { name: name.clone() },
                Duration::from_secs(10),
            );
            println!("button {name}: {result:?}");
            std::thread::sleep(Duration::from_millis(1000));
        }
        if let Some(at) = args.iter().position(|a| a == "--tap") {
            let (x, y) = args
                .get(at + 1)
                .and_then(|p| p.split_once(','))
                .and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)))
                .expect("--tap x,y with 0..1 coordinates");
            // The first touch opens the helper's HID client; give the
            // springboard a moment after start_capture.
            let ping = helper.request(Command::Ping, Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(500));
            let result =
                helper.request(Command::Tap { x, y, hold_ms: 100 }, Duration::from_secs(5));
            println!("tap ({x}, {y}): {result:?} after {ping:?}");
        }
        if let Some(seconds) = args
            .iter()
            .position(|a| a == "--kill-after")
            .and_then(|at| args.get(at + 1))
            .and_then(|s| s.parse::<u64>().ok())
        {
            let helper = helper.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(seconds));
                println!("killing the helper (pid {})", helper.pid());
                helper.kill();
            });
        }

        if let Some(at) = args.iter().position(|a| a == "--snapshot") {
            let path = args.get(at + 1).expect("--snapshot <png>");
            std::thread::sleep(Duration::from_millis(500));
            snapshot(&helper.frames(), std::path::Path::new(path));
            return;
        }
        if let Some(at) = args.iter().position(|a| a == "--headless") {
            let seconds: u64 = args.get(at + 1).and_then(|s| s.parse().ok()).unwrap_or(5);
            headless(&helper, seconds);
            return;
        }

        let click: Option<(f32, f32)> = args
            .iter()
            .position(|a| a == "--click")
            .and_then(|at| args.get(at + 1))
            .and_then(|p| p.split_once(','))
            .and_then(|(u, v)| Some((u.parse().ok()?, v.parse().ok()?)));
        let (input, commands) = mpsc::channel::<Command>();
        {
            let helper = helper.clone();
            std::thread::spawn(move || {
                for command in commands {
                    let label = format!("{command:?}");
                    if let Err(error) = helper.request(command, Duration::from_secs(10)) {
                        eprintln!("{label}: {error}");
                    }
                }
            });
        }

        let platform = gpui_platform::current_platform(false);
        gpui::Application::with_platform(platform).run(move |cx: &mut App| {
            let scale = 860.0 / height;
            let window_size = size(px((width * scale + 48.0) as f32), px(860.0 + 48.0));
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        window_size,
                        cx,
                    ))),
                    ..Default::default()
                },
                |window, cx| {
                    // For `screencapture -R x,y,w,h` in manual checks.
                    let b = window.bounds();
                    println!(
                        "window at {},{},{},{}",
                        f32::from(b.origin.x),
                        f32::from(b.origin.y),
                        f32::from(b.size.width),
                        f32::from(b.size.height)
                    );
                    let view =
                        cx.new(|cx| Preview::new(helper.clone(), input.clone(), click, window, cx));
                    let focus = view.read(cx).focus.clone();
                    window.focus(&focus, cx);
                    view
                },
            )
            .expect("opening the window");
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
        });
    }

    fn fail(helper: &HelperProcess, error: socode_emulator::EmulatorError) -> ! {
        eprintln!("{error}");
        for line in helper.stderr_tail() {
            eprintln!("  helper: {line}");
        }
        std::process::exit(1);
    }

    fn headless(helper: &HelperProcess, seconds: u64) {
        let frames = helper.frames();
        let mut last = frames.generation();
        for _ in 0..seconds {
            std::thread::sleep(Duration::from_secs(1));
            let now = frames.generation();
            println!(
                "{} changes/s, latest {:?}, disconnected {}, {:?}",
                now - last,
                frames.latest().map(|f| f.buffer),
                frames.is_disconnected(),
                helper.receiver_stats()
            );
            last = now;
        }
        for line in helper.stderr_tail() {
            println!("helper: {line}");
        }
    }

    /// Draws the newest frame twice with the app's renderer: upright with
    /// rounded corners at half size, and turned 90 degrees at quarter size.
    fn snapshot(frames: &FrameSource, path: &std::path::Path) {
        use gpui::{
            point, ContentMask, Corners, DevicePixels, PaintSurface, PlatformHeadlessRenderer,
            ScaledPixels, Scene,
        };
        let frame = frames.latest().expect("no frame yet");
        let (w, h) = (frame.buffer.width() as f32, frame.buffer.height() as f32);
        let upright = Bounds::new(
            point(ScaledPixels(0.), ScaledPixels(0.)),
            size(ScaledPixels(w / 2.), ScaledPixels(h / 2.)),
        );
        let turned = Bounds::new(
            point(ScaledPixels(w / 2. + 16.), ScaledPixels(0.)),
            size(ScaledPixels(h / 4.), ScaledPixels(w / 4.)),
        );
        let canvas = size(
            DevicePixels((w / 2. + 16. + h / 4.) as i32),
            DevicePixels((h / 2.) as i32),
        );
        let mut scene = Scene::default();
        for (bounds, rotation, radius) in [
            (upright, SurfaceRotation::R0, w / 2. * 0.13),
            (turned, SurfaceRotation::R90, 0.),
        ] {
            scene.insert_primitive(PaintSurface {
                order: 0,
                bounds,
                content_mask: ContentMask { bounds },
                image_buffer: frame.buffer.retained(),
                corner_radii: Corners::all(ScaledPixels(radius)),
                rotation,
            });
        }
        scene.finish();
        let mut renderer = gpui_apple::metal_renderer::MetalHeadlessRenderer::new();
        let image = renderer
            .render_scene_to_image(&scene, canvas)
            .expect("rendering the snapshot");
        image.save(path).expect("saving the snapshot");
        println!("snapshot of {:?} saved to {}", frame.buffer, path.display());
    }

    struct Preview {
        helper: Arc<HelperProcess>,
        frames: FrameSource,
        input: mpsc::Sender<Command>,
        focus: FocusHandle,
        rotation: SurfaceRotation,
        landscape: bool,
        pressed: bool,
        screen: Bounds<Pixels>,
        seen_generation: u64,
        counted: u64,
        counted_since: Instant,
        rate: u64,
        shown_disconnected: bool,
        _frames_subscription: socode_emulator::contract::Subscription,
    }

    impl Preview {
        fn new(
            helper: Arc<HelperProcess>,
            input: mpsc::Sender<Command>,
            click: Option<(f32, f32)>,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) -> Self {
            if let Some((u, v)) = click {
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    // Read the screen rectangle first: dispatching re-enters
                    // this view.
                    let Ok(b) = this.update(cx, |this, _| this.screen) else {
                        return;
                    };
                    let position = Point::new(
                        b.origin.x + b.size.width * u,
                        b.origin.y + b.size.height * v,
                    );
                    println!("clicking the window at {position:?}");
                    let _ = cx.update(|window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseDown(MouseDownEvent {
                                button: MouseButton::Left,
                                position,
                                modifiers: Default::default(),
                                click_count: 1,
                                first_mouse: false,
                            }),
                            cx,
                        );
                    });
                    // A real click holds the button for a moment.
                    cx.background_executor()
                        .timer(Duration::from_millis(80))
                        .await;
                    let _ = cx.update(|window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseUp(MouseUpEvent {
                                button: MouseButton::Left,
                                position,
                                modifiers: Default::default(),
                                click_count: 1,
                            }),
                            cx,
                        );
                    });
                })
                .detach();
            }
            let frames = helper.frames();
            let (wake, woken) = async_channel::bounded::<()>(1);
            let subscription = frames.on_change(move || {
                let _ = wake.try_send(());
            });
            cx.spawn(async move |this, cx| {
                while woken.recv().await.is_ok() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
            .detach();
            Preview {
                helper,
                frames,
                input,
                focus: cx.focus_handle(),
                rotation: SurfaceRotation::R0,
                landscape: false,
                pressed: false,
                screen: Bounds::default(),
                seen_generation: 0,
                counted: 0,
                counted_since: Instant::now(),
                rate: 0,
                shown_disconnected: false,
                _frames_subscription: subscription,
            }
        }

        /// Window position to framebuffer coordinates (0..1, top-left),
        /// undoing the picture's turn.
        fn to_device(&self, position: Point<Pixels>, clamp: bool) -> Option<(f64, f64)> {
            let b = self.screen;
            if b.size.width <= px(0.) || b.size.height <= px(0.) {
                return None;
            }
            let mut u = f64::from((position.x - b.origin.x) / b.size.width);
            let mut v = f64::from((position.y - b.origin.y) / b.size.height);
            if clamp {
                u = u.clamp(0.0, 1.0);
                v = v.clamp(0.0, 1.0);
            } else if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                return None;
            }
            Some(match self.rotation {
                SurfaceRotation::R0 => (u, v),
                SurfaceRotation::R90 => (v, 1.0 - u),
                SurfaceRotation::R180 => (1.0 - u, 1.0 - v),
                SurfaceRotation::R270 => (1.0 - v, u),
            })
        }

        fn touch(&mut self, phase: TouchPhase, position: Point<Pixels>) {
            // A touch starts only on the screen; once started it follows
            // the pointer to the screen's edge.
            let Some((x, y)) = self.to_device(position, phase != TouchPhase::Begin) else {
                self.pressed = false;
                return;
            };
            let _ = self.input.send(Command::Touch {
                phase,
                x,
                y,
                edge: None,
            });
        }
    }

    impl Render for Preview {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let frame = self.frames.latest();
            let generation = self.frames.generation();
            if generation != self.seen_generation {
                self.seen_generation = generation;
                self.counted += 1;
            }
            if self.counted_since.elapsed() >= Duration::from_secs(1) {
                self.rate = self.counted;
                println!(
                    "{} frames/s painted, {:?}",
                    self.counted,
                    self.helper.receiver_stats()
                );
                self.counted = 0;
                self.counted_since = Instant::now();
            }
            let viewport = window.viewport_size();
            let (mut w, mut h) = frame
                .as_ref()
                .map(|f| (f.buffer.width() as f32, f.buffer.height() as f32))
                .unwrap_or((1206.0, 2622.0));
            if matches!(self.rotation, SurfaceRotation::R90 | SurfaceRotation::R270) {
                std::mem::swap(&mut w, &mut h);
            }
            let pad = 24.0;
            let avail_w = (f32::from(viewport.width) - 2.0 * pad).max(1.0);
            let avail_h = (f32::from(viewport.height) - 2.0 * pad).max(1.0);
            let fit = (avail_w / w).min(avail_h / h);
            let (sw, sh) = (w * fit, h * fit);
            let origin = Point::new(
                px((f32::from(viewport.width) - sw) / 2.0),
                px((f32::from(viewport.height) - sh) / 2.0),
            );
            self.screen = Bounds::new(origin, size(px(sw), px(sh)));
            let radius = px(sw.min(sh) * 0.13);
            let disconnected = self.frames.is_disconnected();
            if disconnected != self.shown_disconnected {
                self.shown_disconnected = disconnected;
                println!(
                    "disconnected: {disconnected}, last frame kept: {:?}",
                    frame.as_ref().map(|f| &f.buffer)
                );
            }

            let mut screen = div()
                .absolute()
                .left(origin.x)
                .top(origin.y)
                .w(px(sw))
                .h(px(sh));
            if let Some(frame) = frame {
                screen = screen.child(
                    gpui::surface(frame.buffer.retained())
                        .size_full()
                        .object_fit(ObjectFit::Fill)
                        .corner_radii(radius)
                        .rotation(self.rotation),
                );
            }
            if disconnected {
                screen = screen.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(radius)
                        .bg(rgba(0x0000_0099))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(0xff6b6b))
                        .child("Disconnected"),
                );
            }
            div()
                .size_full()
                .bg(rgb(0x1c1c1e))
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    match event.keystroke.key.as_str() {
                        "r" => {
                            this.landscape = !this.landscape;
                            let orientation = if this.landscape { "landscape_left" } else { "portrait" };
                            println!("rotate the device to {orientation}");
                            let _ = this.input.send(Command::Rotate {
                                orientation: orientation.into(),
                            });
                        }
                        "t" => {
                            this.rotation = match this.rotation {
                                SurfaceRotation::R0 => SurfaceRotation::R90,
                                SurfaceRotation::R90 => SurfaceRotation::R180,
                                SurfaceRotation::R180 => SurfaceRotation::R270,
                                SurfaceRotation::R270 => SurfaceRotation::R0,
                            };
                            println!("picture turned {:?}", this.rotation);
                        }
                        "h" => drop(this.input.send(Command::Button { name: "home".into() })),
                        "l" => drop(this.input.send(Command::Button { name: "lock".into() })),
                        "a" => drop(this.input.send(Command::Button {
                            name: "app_switcher".into(),
                        })),
                        "k" => {
                            println!("killing the helper (pid {})", this.helper.pid());
                            this.helper.kill();
                        }
                        "q" => cx.quit(),
                        _ => {}
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, _| {
                        this.pressed = true;
                        this.touch(TouchPhase::Begin, event.position);
                    }),
                )
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, _| {
                    if this.pressed && event.pressed_button == Some(MouseButton::Left) {
                        this.touch(TouchPhase::Move, event.position);
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseUpEvent, _, _| {
                        if this.pressed {
                            this.pressed = false;
                            this.touch(TouchPhase::End, event.position);
                        }
                    }),
                )
                .child(screen)
                .child(
                    div()
                        .absolute()
                        .bottom(px(4.))
                        .left(px(8.))
                        .text_xs()
                        .text_color(rgb(0x8e8e93))
                        .child(format!(
                            "{} frames/s  |  r rotate  t turn  h home  l lock  a switcher  k kill helper",
                            self.rate
                        )),
                )
        }
    }
}
