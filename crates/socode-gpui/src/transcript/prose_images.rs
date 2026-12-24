//! `![alt](path)` in an answer: the local image file, drawn in place. Files
//! are read and scaled off-thread, and the decoded copies are bounded.
//! Images on the web are never fetched: an answer can be made to name an
//! address that carries what the agent has read, so they stay links.
use super::*;
use gpui::{App, ImageSource, RenderImage};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_WIDTH: f32 = 560.;
const MAX_HEIGHT: f32 = 360.;
/// The longer side kept decoded: the largest shown size at 2x.
const PIXELS: u32 = 1120;
const CACHE_BYTES: usize = 64 * 1024 * 1024;
/// Images drawn this recently are on the screen, and stay.
const KEEP_RECENT: Duration = Duration::from_secs(2);

enum State {
    Loading,
    Failed,
    Ready(Arc<RenderImage>, (u32, u32)),
}

pub(super) struct ProseImage {
    path: PathBuf,
    state: State,
    used: Instant,
}

impl ProseImage {
    fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let read = path.clone();
        let svg = cx.svg_renderer();
        let work = cx
            .background_executor()
            .spawn(async move { decode(&read, &svg) });
        cx.spawn(async move |this, cx| {
            let state = match work.await {
                Ok((image, size)) => State::Ready(image, size),
                Err(error) => {
                    log::debug!("answer image: {error}");
                    State::Failed
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.state = state;
                cx.notify();
            });
        })
        .detach();
        // GPUI keeps the sprite of a drawn image until told.
        cx.on_release(|this, cx| {
            if let State::Ready(image, _) = &this.state {
                ImageSource::Render(image.clone()).evict(cx);
            }
        })
        .detach();
        Self {
            path,
            state: State::Loading,
            used: Instant::now(),
        }
    }

    fn bytes(&self) -> usize {
        match &self.state {
            State::Ready(image, _) => {
                let size = image.size(0);
                size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4
            }
            _ => 0,
        }
    }
}

/// The image scaled to what is shown, and its own size.
fn decode(path: &Path, svg: &gpui::SvgRenderer) -> Result<(Arc<RenderImage>, (u32, u32)), String> {
    let bytes = socode_core::composer::read_image(path)?;
    let is_svg = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
    if !is_svg {
        let pixels = socode_core::composer::fit_bgra(&bytes, PIXELS)?;
        let size = pixels.dimensions();
        let image = RenderImage::new(vec![image::Frame::new(pixels)]);
        return Ok((Arc::new(image), size));
    }
    let parsed = svg.parse_svg(&bytes).map_err(|error| error.to_string())?;
    let render = |size: gpui::SvgSize| {
        svg.render_parsed(&parsed, size)
            .map_err(|error| error.to_string())
    };
    let image = render(1_f32.into())?;
    let drawn = image.size(0);
    let (width, height) = (drawn.width.0.max(1), drawn.height.0.max(1));
    // Drawn at twice its own size, for sharp lines.
    let size = ((width as u32 / 2).max(1), (height as u32 / 2).max(1));
    let long = width.max(height);
    if long <= PIXELS as i32 {
        return Ok((image, size));
    }
    let fit = |side: i32| (side as i64 * PIXELS as i64 / long as i64).max(1) as i32;
    let fitted = gpui::size(
        gpui::DevicePixels(fit(width)),
        gpui::DevicePixels(fit(height)),
    );
    Ok((render(gpui::SvgSize::ExactSize(fitted))?, size))
}

/// The size an image is shown at: its own, or what fits the answer.
fn shown_size((width, height): (u32, u32)) -> (f32, f32) {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (MAX_WIDTH / width).min(MAX_HEIGHT / height).min(1.);
    (
        (width * scale).round().max(1.),
        (height * scale).round().max(1.),
    )
}

impl TranscriptView {
    /// Lets go of the images drawn longest ago while too many are decoded.
    fn trim_prose_images(&mut self, cx: &App) {
        let mut total: usize = (self.prose_images.values())
            .map(|image| image.read(cx).bytes())
            .sum();
        while total > CACHE_BYTES {
            let oldest = (self.prose_images.iter())
                .map(|(key, image)| (key, image.read(cx)))
                .filter(|(_, image)| image.bytes() > 0 && image.used.elapsed() >= KEEP_RECENT)
                .min_by_key(|(_, image)| image.used)
                .map(|(key, image)| (*key, image.bytes()));
            let Some((key, bytes)) = oldest else {
                break;
            };
            self.prose_images.remove(&key);
            total -= bytes;
        }
    }

    pub(super) fn prose_image(
        &mut self,
        key: (usize, usize),
        url: &str,
        alt: &str,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        // The row's links are resolved, so a local file has its whole path.
        let path = PathBuf::from(url);
        let name: SharedString = if alt.trim().is_empty() {
            path.file_name()
                .map_or_else(|| url.into(), |name| name.to_string_lossy().into_owned())
        } else {
            alt.trim().to_owned()
        }
        .into();
        if !path.is_absolute() || url.starts_with("//") || url.starts_with(r"\\") {
            return div()
                .text_color(content(0.5))
                .child(name)
                .into_any_element();
        }
        let cached = (self.prose_images.get(&key))
            .filter(|image| image.read(cx).path == path)
            .cloned();
        let image = cached.unwrap_or_else(|| {
            self.trim_prose_images(cx);
            let image = cx.new(|cx| ProseImage::new(path.clone(), cx));
            // It takes its real size once decoded.
            cx.observe(&image, move |this, _, cx| {
                if let Some(ix) = this.rows.iter().position(|row| row.key == key) {
                    this.list.remeasure_items(ix..ix + 1);
                }
                cx.notify();
            })
            .detach();
            self.prose_images.insert(key, image.clone());
            image
        });
        let state = image.update(cx, |image, _| {
            image.used = Instant::now();
            match &image.state {
                State::Loading => None,
                State::Failed => Some(None),
                State::Ready(sprite, size) => Some(Some((sprite.clone(), *size))),
            }
        });
        let id = SharedString::from(format!("prose-image-{}-{}", key.0, key.1));
        let menu_url = url.to_owned();
        let frame = div()
            .id(id)
            .max_w_full()
            .rounded(px(10.))
            .overflow_hidden()
            .border_1()
            .border_color(content(0.1))
            .bg(content(0.04))
            .on_mouse_down(gpui::MouseButton::Right, move |event, window, cx| {
                markdown::link_menu(&menu_url, event.position, window, cx);
                cx.stop_propagation();
            });
        match state {
            Some(Some((sprite, size))) => {
                let (width, height) = shown_size(size);
                let open = crate::image_lightbox::Open {
                    items: Arc::from([crate::image_lightbox::Item {
                        source: crate::image_lightbox::Source::Path(path),
                        alt: name.clone(),
                    }]),
                    index: 0,
                };
                frame
                    .debug_selector(|| "prose-image".into())
                    .role(Role::Button)
                    .focusable()
                    .aria_label(format!("Open {name} full screen"))
                    .w(px(width))
                    .h(px(height))
                    .cursor(gpui::CursorStyle::PointingHand)
                    .hover(|s| s.border_color(content(0.24)))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        window.dispatch_action(Box::new(open.clone()), cx);
                    })
                    .child(
                        gpui::img(ImageSource::Render(sprite))
                            .size_full()
                            .object_fit(gpui::ObjectFit::Contain),
                    )
                    .into_any_element()
            }
            state => {
                let failed = state.is_some();
                frame
                    .debug_selector(move || {
                        if failed {
                            "prose-image-failed"
                        } else {
                            "prose-image-loading"
                        }
                        .into()
                    })
                    .max_w(px(460.))
                    .px_3()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(12.))
                    .text_color(content(0.6))
                    .child(icon("image-01", 14.))
                    .child(div().min_w_0().truncate().child(name.clone()))
                    // The file may only be written after the answer names it.
                    .when(failed, |d| {
                        d.role(Role::Button)
                            .focusable()
                            .aria_label(format!("Load {name} again"))
                            .tooltip(crate::theme::tip("Could not load the image. Try again"))
                            .cursor(gpui::CursorStyle::PointingHand)
                            .hover(|s| s.border_color(content(0.24)))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.prose_images.remove(&key);
                                cx.notify();
                            }))
                    })
                    .into_any_element()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[test]
    fn images_keep_their_shape_and_are_never_enlarged() {
        assert_eq!(shown_size((2612, 1002)), (560., 215.));
        assert_eq!(shown_size((1170, 2532)), (166., 360.));
        assert_eq!(shown_size((32, 32)), (32., 32.));
    }

    #[gpui::test]
    fn an_answer_draws_the_local_images_it_names(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("prose-image-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbaImage::from_pixel(200, 100, image::Rgba([255, 0, 0, 255]))
            .save(dir.join("shot.png"))
            .unwrap();
        let (view, cx) = cx.add_window_view(|_, _| {
            let mut view = TranscriptView::new();
            view.file_link_base = Some(dir.to_string_lossy().into_owned());
            view
        });
        cx.executor().allow_parking();
        let row = |role: &str, text: &str| Row {
            role: role.into(),
            text: text.into(),
            first: true,
            sent_at: None,
        };
        view.update(cx, |view, cx| {
            view.replace_history(
                vec![
                    row("user", "Show it"),
                    row(
                        "assistant",
                        "The page:\n![Shot](shot.png)\n\n![Gone](gone.png)",
                    ),
                ],
                cx,
            )
        });
        cx.run_until_parked();
        cx.refresh().unwrap();
        cx.run_until_parked();
        let bounds = cx.debug_bounds("prose-image").expect("the image is drawn");
        assert_eq!(
            (bounds.size.width, bounds.size.height),
            (px(200.), px(100.))
        );
        let failed = cx.debug_bounds("prose-image-failed").expect("a fallback");
        assert!(failed.top() >= bounds.bottom(), "the row took its height");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
