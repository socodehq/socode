use super::model::{Detail, Glyph, Item, Offer, ProjectGroup};
use super::*;
use gpui::{TestAppContext, VisualTestContext, WindowHandle};
use socode_core::memory::Host;
use std::cell::RefCell;

const MB: u64 = 1024 * 1024;

type Events = Rc<RefCell<Vec<MemoryEvent>>>;

fn panel(cx: &mut TestAppContext) -> (WindowHandle<MemoryPanel>, Events) {
    cx.update(|cx| {
        crate::popover::bind(cx);
        super::bind(cx);
    });
    let events: Events = Rc::default();
    let sink = events.clone();
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx| {
                MemoryPanel::new(
                    Rc::new(|_| None),
                    Rc::new(move |event, _, _| sink.borrow_mut().push(event)),
                    cx,
                )
            })
        })
        .unwrap()
    });
    (window, events)
}

fn item(id: ItemId, kind: Kind, title: &str, memory: u64, action: Option<Action>) -> Item {
    Item {
        id,
        kind,
        glyph: Glyph::Icon("terminal"),
        title: title.into(),
        detail: Detail::Text(String::new()),
        memory: memory * MB,
        cpu: 0.,
        action,
    }
}

fn model() -> Model {
    let items = vec![
        item(
            ItemId::Session(1),
            Kind::Agents,
            "Design",
            900,
            Some(Action::StopAnswer),
        ),
        Item {
            detail: Detail::Ready {
                idle: Some(Duration::from_secs(20 * 60)),
            },
            ..item(
                ItemId::Session(2),
                Kind::Agents,
                "Fix CI",
                300,
                Some(Action::StopIdle),
            )
        },
        item(
            ItemId::DockTerminal(5),
            Kind::Terminals,
            "dev.sh",
            600,
            Some(Action::EndTerminal {
                job: Some("socode-gpui".into()),
            }),
        ),
    ];
    let idle_project = ProjectGroup {
        path: "/korsan".into(),
        name: "korsan".into(),
        appearance: Default::default(),
        mark: "korsan".into(),
        items: vec![item(
            ItemId::Page(9),
            Kind::Pages,
            "Docs",
            200,
            Some(Action::SleepPage),
        )],
        memory: 200 * MB,
        idle: Some(Duration::from_secs(2 * 3600)),
        sleep_blocker: None,
    };
    Model {
        host: Host {
            total: 24 * 1024 * MB,
            used: 16 * 1024 * MB,
        },
        total: 2000 * MB,
        kinds: vec![
            (Kind::Agents, 1200 * MB),
            (Kind::Terminals, 600 * MB),
            (Kind::Pages, 200 * MB),
        ],
        projects: vec![
            ProjectGroup {
                path: "/socode".into(),
                name: "socode".into(),
                appearance: Default::default(),
                mark: "socode".into(),
                memory: items.iter().map(|i| i.memory).sum(),
                items,
                idle: None,
                sleep_blocker: Some("A chat is still working".into()),
            },
            idle_project,
        ],
        offers: vec![Offer {
            id: OfferId::Sleep("/korsan".into()),
            title: "Sleep korsan".into(),
            detail: "Unused for 2 h".into(),
            memory: 200 * MB,
            sessions: Vec::new(),
            pids: Vec::new(),
        }],
        ..Model::default()
    }
}

fn open_with_model(window: WindowHandle<MemoryPanel>, cx: &mut VisualTestContext) {
    window
        .update(cx, |panel, w, cx| {
            panel.set_model(model(), Pressure::Normal, cx);
            panel.open(w, cx);
        })
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
fn the_item_opens_with_the_keyboard_and_escape_steps_back_then_closes(cx: &mut TestAppContext) {
    let (window, _) = panel(cx);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut visual, |panel, w, cx| {
            panel.set_model(model(), Pressure::Normal, cx);
            w.focus(&panel.trigger, cx);
        })
        .unwrap();
    visual.run_until_parked();
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    window
        .update(&mut visual, |panel, w, cx| {
            assert!(panel.is_open());
            assert!(panel.panel.is_focused(w));
            panel.show_page(Page::Disk, w, cx);
        })
        .unwrap();
    visual.run_until_parked();
    assert!(visual.debug_bounds("memory-panel").is_some());
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    window
        .update(&mut visual, |panel, _, _| {
            assert!(panel.is_open(), "escape first leaves the page");
            assert_eq!(panel.page, Page::Home);
        })
        .unwrap();
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    window
        .update(&mut visual, |panel, w, _| {
            assert!(!panel.is_open());
            assert!(panel.trigger.is_focused(w), "focus goes back to the item");
        })
        .unwrap();
}

#[gpui::test]
fn work_that_would_be_lost_is_asked_about_in_the_row_first(cx: &mut TestAppContext) {
    let (window, events) = panel(cx);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    open_with_model(window, &mut visual);
    window
        .update(&mut visual, |panel, w, cx| {
            panel.act(ItemId::DockTerminal(5), false, w, cx);
            assert_eq!(panel.asking, Some(ItemId::DockTerminal(5)));
        })
        .unwrap();
    visual.run_until_parked();
    assert!(events.borrow().is_empty(), "nothing ends before the answer");
    window
        .update(&mut visual, |panel, w, cx| {
            panel.act(ItemId::DockTerminal(5), true, w, cx)
        })
        .unwrap();
    visual.run_until_parked();
    assert_eq!(
        events.borrow().as_slice(),
        [MemoryEvent::EndTerminal(ItemId::DockTerminal(5))]
    );
    window
        .update(&mut visual, |panel, _, _| {
            assert_eq!(panel.asking, None);
            let model = panel.model.as_ref().unwrap();
            assert!(
                model.item(&ItemId::DockTerminal(5)).is_none(),
                "the row goes"
            );
            assert_eq!(model.total, 1400 * MB, "and its memory with it");
            assert!(
                panel
                    .note
                    .as_ref()
                    .is_some_and(|n| n.contains("freed 600 MB"))
            );
        })
        .unwrap();
}

#[gpui::test]
fn an_idle_agent_stops_without_asking(cx: &mut TestAppContext) {
    let (window, events) = panel(cx);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    open_with_model(window, &mut visual);
    window
        .update(&mut visual, |panel, w, cx| {
            panel.act(ItemId::Session(2), false, w, cx);
            assert_eq!(panel.asking, None);
            assert!(
                panel
                    .model
                    .as_ref()
                    .unwrap()
                    .item(&ItemId::Session(2))
                    .is_none()
            );
        })
        .unwrap();
    visual.run_until_parked();
    // The panel stops it itself; the shell is not involved.
    assert!(events.borrow().is_empty());
}

#[gpui::test]
fn review_frees_what_is_checked(cx: &mut TestAppContext) {
    let (window, events) = panel(cx);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    open_with_model(window, &mut visual);
    window
        .update(&mut visual, |panel, w, cx| {
            panel.review = Some(HashSet::from([OfferId::Sleep("/korsan".into())]));
            cx.notify();
            panel.free_up(w, cx);
            assert!(panel.review.is_none());
            assert!(
                panel
                    .note
                    .as_ref()
                    .is_some_and(|n| n.as_ref() == "Freed 200 MB")
            );
        })
        .unwrap();
    visual.run_until_parked();
    assert_eq!(
        events.borrow().as_slice(),
        [MemoryEvent::Sleep(vec!["/korsan".into()])]
    );
}

#[gpui::test]
fn rows_keep_their_place_while_the_panel_is_open(cx: &mut TestAppContext) {
    let (window, _) = panel(cx);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    open_with_model(window, &mut visual);
    window
        .update(&mut visual, |panel, _, cx| {
            let first = panel.rank[&ItemId::Session(1)];
            // The terminal grows past the chat; the open panel keeps the order.
            let mut next = model();
            next.projects[0].items[2].memory = 5000 * MB;
            panel.set_model(next, Pressure::Normal, cx);
            assert_eq!(panel.rank[&ItemId::Session(1)], first);
        })
        .unwrap();
}

#[gpui::test]
fn the_dot_follows_memory_pressure(cx: &mut TestAppContext) {
    let (window, _) = panel(cx);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    window
        .update(&mut visual, |panel, _, cx| {
            panel.set_model(model(), Pressure::Warning, cx);
            assert_eq!(panel.pressure, Pressure::Warning);
        })
        .unwrap();
    visual.run_until_parked();
    assert!(visual.debug_bounds("footer-memory").is_some());
    assert_eq!(
        view::pressure_color(Pressure::Warning),
        gpui::rgb(0xfbbf24).into()
    );
}
