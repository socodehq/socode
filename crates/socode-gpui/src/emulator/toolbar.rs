//! The emulator tab's toolbar (B4, C7): the phone icon and the device name
//! (the picker's trigger), the connection state, then Rotate, Home and Shut
//! down (or Connect), and a menu with the platform's other buttons and the
//! window placement (B15). Below it, one line for who drives the device and
//! for errors.

use super::{EmulatorView, EmulatorViewEvent, copy};
use crate::popover::{Anchor, Menu, MenuAction, MenuEvent, MenuItem, MenuStyle, Side};
use crate::theme::{self, content};
use gpui::{AnyElement, App, Context, FontWeight, Window, div, prelude::*, px};
use socode_emulator::contract::{Button, Platform};

/// The recording state's red.
const RED: u32 = 0xef4444;

/// The toolbar row's height in points.
pub(super) const HEIGHT: f32 = 36.;
/// The device name's widest (Orca's 224 px picker).
const NAME_WIDTH: f32 = 224.;

/// The overflow menu's buttons for a platform (B4's decision: Android's
/// gesture navigation has no on-screen Back).
fn platform_buttons(platform: Platform) -> &'static [(Button, &'static str)] {
    match platform {
        Platform::Ios => &[
            (Button::Lock, "Lock"),
            (Button::SideButton, "Side Button"),
            (Button::Siri, "Siri"),
            (Button::Recents, "App Switcher"),
        ],
        Platform::Android => &[
            (Button::Back, "Back"),
            (Button::Recents, "Recents"),
            (Button::Power, "Power"),
            (Button::VolumeUp, "Volume Up"),
            (Button::VolumeDown, "Volume Down"),
        ],
    }
}

impl EmulatorView {
    pub(super) fn toolbar(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let live = self.live();
        let interactive = self.interactive();
        let busy = self.busy.is_some();
        let name = self
            .device_name()
            .unwrap_or_else(|| copy::CHOOSE.to_string());
        let status = copy::status(self.session.as_ref(), busy);
        let picker_open = self.picker.is_some();
        let trigger = div()
            .id("emulator-device-picker")
            .role(gpui::Role::Button)
            .aria_label(copy::CHOOSE)
            .tooltip(theme::tip(copy::CHOOSE))
            .relative()
            .flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .max_w(px(NAME_WIDTH))
            .px_1p5()
            .h(px(24.))
            .rounded_md()
            .cursor_pointer()
            .when(picker_open, |d| d.bg(content(0.1)))
            .hover(|s| s.bg(content(0.08)))
            .child(self.picker_anchor.probe())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(content(0.9))
                    .child(name),
            )
            .child(theme::icon("chevron-down-2", 12.))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_picker(window, cx)));
        // L4: a physical iPhone takes no input, rotation or buttons.
        let physical = self.physical_ios();
        let rotate = (!physical).then(|| {
            theme::icon_button_enabled("emulator-rotate", "Rotate", "rotate-clockwise", live)
                .when(live, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.rotate(cx)))
                })
        });
        let home = (!physical).then(|| {
            theme::icon_button_enabled("emulator-home", "Home", "home-01", interactive)
                .when(interactive, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.press(Button::Home, cx)))
                })
        });
        let recording = self.extras.recording.clone();
        // L2: record, or stop the recording that runs.
        let record = (live && !physical).then(|| {
            let (label, icon) = if recording.is_some() {
                ("Stop Recording", "square")
            } else {
                ("Record Screen", "circle-dot")
            };
            theme::icon_button_enabled("emulator-record", label, icon, !self.extras.record_busy)
                .when(recording.is_some(), |d| d.text_color(gpui::rgb(RED)))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_recording(cx)))
        });
        let recording_label = recording.map(|state| {
            div()
                .id("emulator-recording")
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_1()
                .text_size(px(12.))
                .text_color(gpui::rgb(RED))
                .child(div().size(px(7.)).rounded_full().bg(gpui::rgb(RED)))
                .child(super::extras::recording_label(state.elapsed))
                .tooltip(theme::tip(state.path.to_string_lossy().into_owned()))
        });
        // L7: Android audio on the Mac and its mute.
        let audio = self
            .extras
            .audio
            .clone()
            .filter(|_| live && self.platform() == Some(Platform::Android));
        let audio_buttons = audio.map(|audio| {
            let toggle = theme::icon_button(
                "emulator-audio",
                if audio.enabled {
                    "Stop Device Audio"
                } else {
                    "Play Device Audio"
                },
                "emulator-audio",
            )
            .when(audio.enabled, |d| {
                d.bg(content(0.1)).text_color(content(0.9))
            })
            .on_click(cx.listener(|this, _, _, cx| this.toggle_audio(cx)));
            let mute = audio.enabled.then(|| {
                theme::icon_button(
                    "emulator-mute",
                    if audio.muted { "Unmute" } else { "Mute" },
                    if audio.muted {
                        "volume-off"
                    } else {
                        "volume-high"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx)))
            });
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(toggle)
                .children(mute)
        });
        let power: AnyElement = if self.session.is_some() && !busy {
            let label = if physical {
                "Disconnect device"
            } else {
                "Shut down emulator"
            };
            theme::icon_button("emulator-shut-down", label, "power-service")
                .on_click(cx.listener(|this, _, _, cx| this.shut_down(cx)))
                .into_any_element()
        } else {
            let label = if busy { copy::WORKING } else { "Connect" };
            crate::settings::widgets::secondary_button("emulator-connect", label, false, busy)
                .py(px(2.))
                .child(label)
                .when(!busy, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| {
                        let device = this.device();
                        this.attach(device, cx);
                    }))
                })
                .into_any_element()
        };
        let more = theme::icon_button("emulator-more", "More emulator actions", "more-horizontal")
            .relative()
            .child(self.menu_anchor.probe())
            .on_click(cx.listener(|this, _, window, cx| this.open_menu(window, cx)));
        div()
            .id("emulator-toolbar")
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .h(px(HEIGHT))
            .px_2()
            .border_b_1()
            .border_color(content(0.08))
            .child(theme::icon("smart-phone", 14.).text_color(content(0.6)))
            .child(trigger)
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .text_color(content(if status == copy::CONNECTED { 0.55 } else { 0.4 }))
                    .child(status),
            )
            .children(recording_label)
            .child(div().flex_1())
            .children(audio_buttons)
            .children(record)
            .children(rotate)
            .children(home)
            .child(power)
            .child(more)
            .into_any_element()
    }

    /// The line under the toolbar: the Device Hub problem (F1, C10), user
    /// control (C7), the selection message (A24) or an error.
    pub(super) fn notice(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let line = |text: String, red: bool| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1p5()
                .border_b_1()
                .border_color(content(0.06))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(if red {
                    gpui::rgb(0xef4444).into()
                } else {
                    content(0.65)
                })
                .child(div().flex_1().min_w_0().child(text))
        };
        // Device Hub first: while it holds the input nothing else works.
        if let Some(blocked) = self.device_hub.clone() {
            let button = |id: &'static str, label: &'static str, disabled: bool| {
                crate::settings::widgets::secondary_button(id, label, false, disabled)
                    .py(px(1.))
                    .child(label)
            };
            let row = match self.repair {
                super::Repair::Idle => line(blocked, true)
                    .when(self.platform() == Some(Platform::Ios), |d| {
                        d.child(
                            button("emulator-repair-input", "Repair Input\u{2026}", false)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.repair_input(false, cx)),
                                ),
                        )
                    })
                    .when(!device_hub_typing(), |d| {
                        d.child(
                            button("emulator-allow-typing", "Allow Typing\u{2026}", false)
                                .on_click(
                                    cx.listener(|_, _, _, cx| allow_typing_through_device_hub(cx)),
                                ),
                        )
                    }),
                super::Repair::Confirming => line(copy::REPAIR_CONFIRMATION.into(), false)
                    .child(
                        button("emulator-repair-cancel", "Cancel", false)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_repair(cx))),
                    )
                    .child(
                        button("emulator-repair-confirm", "Repair", false)
                            .on_click(cx.listener(|this, _, _, cx| this.repair_input(true, cx))),
                    ),
                super::Repair::Running => line(copy::REPAIRING.into(), false),
            };
            return Some(row.into_any_element());
        }
        if let Some(session) = &self.session
            && let Some(text) = copy::control_line(session)
        {
            let holding = session.user_control.is_some();
            return Some(
                line(text, false)
                    .when(holding, |d| {
                        d.child(
                            crate::settings::widgets::secondary_button(
                                "emulator-give-back",
                                "Give back control",
                                false,
                                false,
                            )
                            .py(px(1.))
                            .child("Give back control")
                            .on_click(cx.listener(|this, _, _, cx| this.give_back_control(cx))),
                        )
                    })
                    .into_any_element(),
            );
        }
        if let Some(reason) = self.selection {
            return Some(line(copy::selection_message(reason).into(), false).into_any_element());
        }
        if let Some(error) = &self.error {
            return Some(
                line(error.clone(), true)
                    .child(
                        theme::icon_button("emulator-dismiss-error", "Dismiss", "x").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.error = None;
                                cx.notify();
                            }),
                        ),
                    )
                    .into_any_element(),
            );
        }
        if self.keys.is_capturing() {
            return Some(line(copy::CAPTURE_HINT.into(), false).into_any_element());
        }
        // L7: why device audio does not play.
        if let Some(reason) = self
            .extras
            .audio
            .as_ref()
            .filter(|a| a.enabled && a.status == "unavailable")
            .and_then(|a| a.reason.clone())
        {
            return Some(line(format!("Device audio: {reason}"), false).into_any_element());
        }
        // L2: where the last recording went.
        if let Some(path) = &self.last_recording {
            return Some(
                line(format!("Saved {}", path.display()), false)
                    .child(
                        theme::icon_button("emulator-dismiss-saved", "Dismiss", "x").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.last_recording = None;
                                cx.notify();
                            }),
                        ),
                    )
                    .into_any_element(),
            );
        }
        None
    }

    pub(super) fn open_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let interactive = self.interactive();
        let mut items: Vec<MenuItem> = Vec::new();
        if let Some(platform) = self.platform().filter(|_| !self.physical_ios()) {
            for (button, label) in platform_buttons(platform) {
                items.push(
                    MenuAction::new(format!("button:{}", button.as_str()), *label)
                        .disabled(!interactive)
                        .into(),
                );
            }
            items.push(MenuItem::Separator);
        }
        items.extend(self.extras_menu_items());
        items.push(
            MenuAction::new("devices", "Choose Device\u{2026}")
                .icon("smart-phone")
                .into(),
        );
        items.push(if self.in_window {
            MenuAction::new("to-pane", "Move Back to Pane")
                .icon("app-window")
                .into()
        } else {
            MenuAction::new("to-window", "Move to Separate Window")
                .icon("window-restore")
                .into()
        });
        let menu = cx.new(|cx| {
            Menu::new("Emulator actions", items, window, cx)
                .width(220.)
                .style(MenuStyle::Explorer)
        });
        let events = cx.subscribe_in(&menu, window, |this, _, event: &MenuEvent, window, cx| {
            this.menu = None;
            if let MenuEvent::Picked(id, _) = event {
                this.menu_choice(id, window, cx);
            }
            cx.notify();
        });
        self.menu = Some((menu, events));
        cx.notify();
    }

    fn menu_choice(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            "devices" => self.toggle_picker(window, cx),
            "to-window" => cx.emit(EmulatorViewEvent::MoveToWindow),
            "to-pane" => cx.emit(EmulatorViewEvent::MoveToPane),
            _ if self.extras_menu_choice(id, cx) => {}
            _ => {
                if let Some(button) = id.strip_prefix("button:").and_then(Button::parse) {
                    self.press(button, cx);
                }
            }
        }
    }

    pub(super) fn menu_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (menu, _) = self.menu.as_ref()?;
        Some(
            crate::popover::menu_popover(menu, Anchor::Slot(self.menu_anchor.clone()), cx)
                .side(Side::Bottom)
                .into_any_element(),
        )
    }
}

/// Whether typing reaches a simulator while Device Hub holds it (F1).
fn device_hub_typing() -> bool {
    #[cfg(target_os = "macos")]
    {
        socode_emulator::ios::backend::device_hub_typing()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// "Allow Typing…": asks macOS for the Accessibility permission (its prompt
/// lists SOCode, which the simulator helper shares; open question 10) and
/// opens the Accessibility list in System Settings.
fn allow_typing_through_device_hub(cx: &mut App) {
    #[cfg(target_os = "macos")]
    {
        socode_emulator::ios::device_hub_keyboard::request_post_event_access();
        cx.open_url(copy::ACCESSIBILITY_SETTINGS_URL);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = cx;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_platform_offers_its_own_buttons() {
        let ios: Vec<_> = platform_buttons(Platform::Ios)
            .iter()
            .map(|b| b.0)
            .collect();
        assert!(ios.contains(&Button::Lock) && ios.contains(&Button::Siri));
        assert!(!ios.contains(&Button::Back));
        let android: Vec<_> = platform_buttons(Platform::Android)
            .iter()
            .map(|b| b.0)
            .collect();
        assert!(android.contains(&Button::Back) && android.contains(&Button::VolumeDown));
        for (button, _) in platform_buttons(Platform::Android) {
            assert_eq!(Button::parse(button.as_str()), Some(*button));
        }
    }
}
