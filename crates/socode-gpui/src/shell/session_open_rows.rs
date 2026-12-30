//! The activity panel's rows for what is open now: the chat's browser pages and its
//! worktree's mobile emulator. Nothing open, no section.
use super::session_menu::{menu_row, pressable, row_tip, without_user_info};
use super::*;
use crate::emulator::copy;
use std::path::Path;

/// The pages with a row of their own; the others are in the last row's menu.
const PAGES: usize = 3;

/// `address` without a login, a query or a fragment, which can hold secrets.
fn plain_address(address: &str) -> String {
    if address.starts_with("data:") {
        return "data:".into();
    }
    let end = address.find(['?', '#']).unwrap_or(address.len());
    without_user_info(&address[..end])
}

impl Shell {
    fn session_pages(&self, host: i64) -> Vec<i64> {
        let ws = &self.workspace;
        let mut pages: Vec<i64> = (ws.browser_panes.iter())
            .filter(|(id, page)| {
                (page.owner == host
                    || page.opened_by == Some(host)
                    || ws.panel_of(**id) == Some(host))
                    && !ws.browse.owns(**id)
                    && ws.is_open(**id)
            })
            .map(|(id, _)| *id)
            .collect();
        pages.sort_by_key(|id| id.unsigned_abs());
        pages
    }

    pub(super) fn session_emulator(&self, host: i64, cx: &App) -> Option<i64> {
        if self.workspace.emulator_panes.is_empty() {
            return None;
        }
        let folder = Path::new(self.session_working_copy(host, cx));
        self.emulator_pane_of(&socode_core::emulator_bridge::worktree_key(folder), cx)
    }

    /// The device an emulator shows, or its title without one.
    pub(super) fn emulator_name(&self, pane: i64, cx: &App) -> String {
        (self.emulator_views.get(&pane))
            .and_then(|slot| slot.view.read(cx).device_name())
            .or_else(|| Some(self.workspace.emulator_panes.get(&pane)?.label.clone()))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| copy::TITLE.into())
    }

    /// A page's title and address, as its row and the menu show them.
    fn page_face(&self, page: i64, cx: &App) -> (String, String) {
        let url = match self.browser_pages.get(&page) {
            Some((view, _)) => view.read(cx).url.clone(),
            None => (self.workspace.browser_panes.get(&page))
                .map_or_else(String::new, |state| state.url.clone()),
        };
        let title = self.browser_pane_title(page, cx).unwrap_or_default();
        // A page without a title reports its address as one.
        let title = if url.contains(&title) {
            plain_address(&title)
        } else {
            title
        };
        let address = if url.is_empty() { "about:blank" } else { &url };
        (title, plain_address(address))
    }

    pub(super) fn menu_open_section(
        &self,
        host: i64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pages = self.session_pages(host);
        let mut rows: Vec<AnyElement> = Vec::new();
        for page in pages.iter().copied().take(PAGES) {
            let (title, address) = self.page_face(page, cx);
            let row = menu_row(
                ("session-menu-page", page.unsigned_abs() as usize),
                format!("session-menu-page-{page}"),
                self.browse_row_favicon(page, &address, cx),
                title.clone(),
            );
            rows.push(self.open_tab_row(row, host, page, &title, &address, cx));
        }
        let more = pages.len().saturating_sub(PAGES);
        if more > 0 {
            let label = format!("{more} more");
            let row = menu_row(
                ("session-menu-pages", host as usize),
                format!("session-menu-pages-{host}"),
                icon("more-horizontal", 16.),
                label.clone(),
            );
            let hint = ("More pages", "The other pages this chat has open");
            let target = MenuTarget::SessionPages(host);
            rows.push(
                self.row_with_menu(row, label, hint, target, cx)
                    .into_any_element(),
            );
        }
        if let Some(pane) = self.session_emulator(host, cx) {
            let name = self.emulator_name(pane, cx);
            let state = (self.emulator_views.get(&pane))
                .map_or(copy::NOT_CONNECTED, |slot| slot.view.read(cx).state_text());
            let row = menu_row(
                ("session-menu-emulator", host as usize),
                format!("session-menu-emulator-{host}"),
                icon("smart-phone", 16.),
                name.clone(),
            );
            rows.push(self.open_tab_row(row, host, pane, &name, state, cx));
        }
        (!rows.is_empty()).then(|| self.folding_section(host, "open", "Open", None, rows, cx))
    }

    fn open_tab_row(
        &self,
        row: gpui::Stateful<gpui::Div>,
        host: i64,
        pane: i64,
        title: &str,
        detail: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        pressable(row, format!("Show {title}"), false)
            .tooltip(row_tip(title, detail))
            .on_click(
                cx.listener(move |this, _, window, cx| this.show_open_tab(host, pane, window, cx)),
            )
            .into_any_element()
    }

    /// `pane` where it is: a panel, hidden or not, a group or a window.
    pub(super) fn show_open_tab(
        &mut self,
        host: i64,
        pane: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.emulator_panes.contains_key(&pane) {
            self.open_emulator_pane(pane, window, cx);
        } else if self.workspace.is_open(pane) {
            self.open_in_workspace(pane, OpenIn::default(), window, cx);
        }
        self.menu_chose(host, cx);
    }

    pub(super) fn session_pages_menu(
        &self,
        host: i64,
        cx: &App,
    ) -> (SharedString, Vec<MenuItem>, f32, MenuStyle) {
        let items = (self.session_pages(host).into_iter().skip(PAGES))
            .map(|page| {
                MenuAction::new(page.to_string(), self.page_face(page, cx).0)
                    .icon("globe")
                    .into()
            })
            .collect();
        ("More pages".into(), items, 280., MenuStyle::Explorer)
    }
}

#[cfg(test)]
#[path = "session_open_rows_tests.rs"]
mod tests;
