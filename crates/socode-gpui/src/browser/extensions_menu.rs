//! The page's extensions as Chrome shows them: the pinned ones' buttons, and
//! a puzzle button whose menu lists every enabled one. A press on a row opens
//! the extension's popup under the puzzle button, the pin beside it shows or
//! hides its button, and Manage Extensions opens Settings. In the page's
//! toolbar in Dev mode; on the bar over the page in Browser mode.
use super::*;

const WIDTH: f32 = 260.;

/// The menu's state in a page.
#[derive(Default)]
pub(super) struct ExtensionsMenu {
    pub(super) open: bool,
    /// The puzzle button, as last drawn.
    button: AnchorSlot,
}

impl BrowserPage {
    /// The page's profile runs extensions: the throwaway ones of agents do
    /// not. An empty tab shows them too, so a new extension is seen at once.
    fn runs_extensions(&self) -> bool {
        extensions::profile_key(&self.profile()).is_some()
    }

    pub(super) fn extensions_menu_open(&self) -> bool {
        self.extensions_menu.open && self.runs_extensions()
    }

    /// The pinned extensions' buttons; with `ink`, for the bar over the page.
    pub(crate) fn pinned_extensions(&self, ink: Option<gpui::Hsla>) -> Vec<AnyElement> {
        if !self.runs_extensions() {
            return Vec::new();
        }
        extensions::toolbar::pinned_buttons(&self.profile(), self.extension_tab_id(), ink)
    }

    /// The puzzle button; with `ink`, for the bar over the page, where a
    /// tooltip would draw over the page.
    pub(crate) fn extensions_button(
        &self,
        ink: Option<gpui::Hsla>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.runs_extensions() {
            return None;
        }
        let open = self.extensions_menu_open();
        let button = match ink {
            None => icon_button("browser-extensions", "Extensions", "puzzle")
                .size(px(24.))
                .when(open, |b| b.bg(content(0.1))),
            Some(ink) => div()
                .id("browser-extensions")
                .role(gpui::Role::Button)
                .aria_label("Extensions")
                .cursor_pointer()
                .size(px(30.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .when(open, |b| b.bg(ink.opacity(0.12)))
                .hover(move |s| s.bg(ink.opacity(0.12)))
                .child(icon("puzzle", 15.).text_color(ink.opacity(0.72))),
        };
        Some(
            div()
                .relative()
                .flex_shrink_0()
                .child(self.extensions_menu.button.probe())
                .child(
                    button
                        .debug_selector(|| "browser-extensions".into())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            let open = !this.extensions_menu.open;
                            this.close_page_popovers(cx);
                            this.extensions_menu.open = open;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    /// Opens the popup of the extension with `id` under the puzzle button,
    /// in the page's own window.
    pub(crate) fn open_extension(&self, id: &str, window: &Window) {
        extensions::toolbar::open_under(
            &self.profile(),
            id,
            self.extension_tab_id(),
            self.extensions_menu.button.get(),
            window,
        );
    }

    /// The menu, under the puzzle button.
    pub(super) fn extensions_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.extensions_menu_open() {
            return None;
        }
        let rows: Vec<AnyElement> =
            extensions::toolbar::menu_rows(&self.profile(), self.extension_tab_id())
                .into_iter()
                .enumerate()
                .map(|(ix, row)| self.extension_menu_row(ix, row, cx))
                .collect();
        let weak = cx.weak_entity();
        Some(
            popover(
                "browser-extensions-popover",
                Anchor::Slot(self.extensions_menu.button.clone()),
            )
            .align(Align::End)
            .width(WIDTH)
            .max_height(420.)
            .padding(6.)
            .on_dismiss(move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.extensions_menu.open = false;
                    cx.notify();
                });
            })
            .child(
                div()
                    .id("browser-extensions-list")
                    .debug_selector(|| "browser-extensions-list".into())
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .text_size(px(13.))
                    .when(rows.is_empty(), |d| {
                        d.child(
                            div()
                                .px_2()
                                .py_1()
                                .text_color(content(0.5))
                                .child("No extensions are on."),
                        )
                    })
                    .children(rows)
                    .child(div().my(px(6.)).h(px(1.)).flex_shrink_0().bg(content(0.1)))
                    .child(
                        div()
                            .id("browser-extensions-manage")
                            .debug_selector(|| "browser-extensions-manage".into())
                            .role(gpui::Role::Button)
                            .aria_label("Manage Extensions")
                            .h(px(30.))
                            .flex_shrink_0()
                            .px_2()
                            .flex()
                            .items_center()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(content(0.07)))
                            .child("Manage Extensions")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_page_popovers(cx);
                                cx.emit(PageRequest::SiteControls(SiteAsk::ManageExtensions));
                            })),
                    ),
            )
            .into_any_element(),
        )
    }

    fn extension_menu_row(
        &self,
        ix: usize,
        row: extensions::toolbar::MenuRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (id, pinned) = (row.id.clone(), row.pinned);
        let label = if pinned { "Unpin" } else { "Pin" };
        let pin = div()
            .id(("browser-extension-pin", ix))
            .debug_selector(move || format!("browser-extension-pin-{ix}"))
            .role(gpui::Role::Button)
            .aria_label(format!("{label} {}", row.name))
            .tooltip(crate::theme::tip(label))
            .size(px(24.))
            .flex_shrink_0()
            .rounded_md()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(content(0.1)))
            .child(icon("pin", 14.).text_color(if pinned {
                crate::theme::accent_color()
            } else {
                content(0.4)
            }))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                extensions::set_pinned(&id, !pinned);
            });
        div()
            .id(("browser-extension-row", ix))
            .debug_selector(move || format!("browser-extension-row-{ix}"))
            .h(px(32.))
            .flex_shrink_0()
            .pl_2()
            .pr_1()
            .flex()
            .items_center()
            .gap_2()
            .rounded_md()
            .child(row.icon)
            .child(div().flex_1().min_w_0().truncate().child(row.name.clone()))
            .map(|d| {
                if !row.action {
                    // Nothing to open: it works in the pages by itself.
                    return d.opacity(0.5);
                }
                d.role(gpui::Role::Button)
                    .aria_label(row.name)
                    .cursor_pointer()
                    .hover(|s| s.bg(content(0.07)))
                    .child(pin)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_page_popovers(cx);
                        cx.emit(PageRequest::SiteControls(SiteAsk::OpenExtension(
                            row.id.clone(),
                        )));
                    }))
            })
            .into_any_element()
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[gpui::test]
    fn the_toolbars_puzzle_button_opens_and_closes_the_menu(cx: &mut gpui::TestAppContext) {
        cx.update(super::super::bind);
        let root = tempfile::tempdir().unwrap();
        let path = root.path().to_path_buf();
        let (page, cx) = cx.add_window_view(move |_, cx| {
            BrowserPage::new("https://a.test/x".into(), String::new(), 100, path, cx)
        });
        cx.run_until_parked();
        let puzzle = cx.debug_bounds("browser-extensions").expect("the button");
        cx.simulate_click(puzzle.center(), Default::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("browser-extensions-list").is_some());
        assert!(page.read_with(cx, |page, _| page.page_popover_open()));
        cx.simulate_click(puzzle.center(), Default::default());
        cx.run_until_parked();
        assert!(!page.read_with(cx, |page, _| page.page_popover_open()));
        // Agents' throwaway profiles run no extension.
        page.update(cx, |page, cx| {
            page.host.options.borrow_mut().profile = socode_cef::Profile::Ephemeral("a".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("browser-extensions").is_none());
    }
}
