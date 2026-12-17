//! Tab icons for Browser mode's sidebar (`socode_core::browser::favicon`).
//! An icon goes by the first address its page reports; the page's other
//! addresses (`offer`) and its site's touch icon are the candidates, and the
//! first at least `SHARP` pixels wide wins, else the biggest. Each address is
//! fetched once per run, off the main thread, and drawn there ahead at twice
//! each size the app shows icons at, so a Retina screen gets them pixel for
//! pixel. The store notifies its observers when an icon arrives; one that
//! fails is not asked for again.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

use gpui::{App, AppContext as _, Context, Entity, Global, Image, ImageFormat};
use socode_core::browser::favicon;

/// The pixel sizes icons are drawn ahead at: twice the 16, 20 and 24 points
/// the sidebar, its compact rail and the split drop card show them at.
const PIXELS: [u32; 3] = [32, 40, 48];
/// The side a candidate needs to win outright: a sidebar row's 16 points.
const SHARP: u32 = 32;

/// An icon drawn at each of `PIXELS`, and whether it came big enough.
#[derive(Clone)]
struct Drawn {
    sharp: bool,
    images: Vec<(u32, Arc<Image>)>,
}

enum Icon {
    /// Being chosen; what it showed before, if anything.
    Loading(Option<Drawn>),
    Ready(Drawn),
    Failed,
}

/// Each address's icon, loaded at most once however many pages name it.
type Loads = Arc<Mutex<HashMap<String, Arc<OnceLock<Option<(u32, Drawn)>>>>>>;

pub(crate) struct Favicons {
    icons: HashMap<String, Icon>,
    /// The candidates pages offered for an icon, best first.
    offered: HashMap<String, Vec<String>>,
    loads: Loads,
}

struct Store(Entity<Favicons>);
impl Global for Store {}

/// The app's one store, made on first use.
pub(crate) fn store(cx: &mut App) -> Entity<Favicons> {
    if let Some(store) = cx.try_global::<Store>() {
        return store.0.clone();
    }
    let store = cx.new(|_| Favicons {
        icons: HashMap::new(),
        offered: HashMap::new(),
        loads: Arc::default(),
    });
    cx.set_global(Store(store.clone()));
    store
}

/// The icon at `url`, drawn for `points` (its side on screen), if it has
/// arrived; asks for it otherwise.
pub(crate) fn icon(url: &str, points: f32, cx: &mut App) -> Option<Arc<Image>> {
    let store = store(cx);
    if let Some(icon) = store.read(cx).icons.get(url) {
        return match icon {
            Icon::Ready(drawn) | Icon::Loading(Some(drawn)) => Some(drawn.at(points)),
            Icon::Loading(None) | Icon::Failed => None,
        };
    }
    store.update(cx, |store, cx| store.resolve(url.to_owned(), cx));
    None
}

/// The addresses a page reports for its icon (`urls`, the first naming it)
/// on `page`: an icon not chosen yet, or chosen too small, looks again.
pub(crate) fn offer(url: &str, urls: &[String], page: &str, cx: &mut App) {
    let candidates = favicon::candidates(urls, page);
    store(cx).update(cx, |store, cx| store.offer(url.to_owned(), candidates, cx));
}

impl Drawn {
    /// The image drawn for `points`: the smallest at least twice as big,
    /// else the biggest.
    fn at(&self, points: f32) -> Arc<Image> {
        let pixels = (points * 2.).round() as u32;
        (self.images.iter())
            .find(|(size, _)| *size >= pixels)
            .or(self.images.last())
            .map(|(_, image)| image.clone())
            .expect("icons are drawn at every size")
    }
}

impl Favicons {
    fn offer(&mut self, url: String, candidates: Vec<String>, cx: &mut Context<Self>) {
        if self.offered.get(&url) == Some(&candidates) {
            return;
        }
        self.offered.insert(url.clone(), candidates);
        // A load under way looks again when it is done.
        let again = match self.icons.get(&url) {
            None | Some(Icon::Loading(_)) => false,
            Some(Icon::Ready(drawn)) => !drawn.sharp,
            Some(Icon::Failed) => true,
        };
        if again {
            self.resolve(url, cx);
        }
    }

    /// What `url`'s icon can be: what its page offered, or the address
    /// itself and its site's touch icon.
    fn candidates(&self, url: &str) -> Vec<String> {
        (self.offered.get(url).cloned())
            .unwrap_or_else(|| favicon::candidates(&[url.to_owned()], url))
    }

    fn resolve(&mut self, url: String, cx: &mut Context<Self>) {
        // Tests make no requests.
        if cfg!(test) {
            self.icons.insert(url, Icon::Failed);
            return;
        }
        let shown = match self.icons.remove(&url) {
            Some(Icon::Ready(drawn) | Icon::Loading(Some(drawn))) => Some(drawn),
            _ => None,
        };
        self.icons.insert(url.clone(), Icon::Loading(shown));
        let candidates = self.candidates(&url);
        let work = {
            let (candidates, loads) = (candidates.clone(), self.loads.clone());
            cx.background_executor().spawn(async move {
                favicon::choose(&candidates, SHARP, |candidate| load(&loads, candidate))
            })
        };
        cx.spawn(async move |this, cx| {
            let chosen = work.await;
            let _ = this.update(cx, |this, cx| {
                let shown = match this.icons.remove(&url) {
                    Some(Icon::Loading(shown)) => shown,
                    _ => None,
                };
                let icon = match chosen.or(shown) {
                    Some(drawn) => Icon::Ready(drawn),
                    None => Icon::Failed,
                };
                let settled = matches!(&icon, Icon::Ready(drawn) if drawn.sharp);
                this.icons.insert(url.clone(), icon);
                // The page offered others while these loaded.
                if !settled && this.candidates(&url) != candidates {
                    this.resolve(url, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// The icon at `url` and its side, fetched and drawn the first time any
/// page asks for it. Blocks.
fn load(loads: &Loads, url: &str) -> Option<(u32, Drawn)> {
    let cell = {
        let mut loads = loads.lock().unwrap_or_else(|e| e.into_inner());
        loads.entry(url.to_owned()).or_default().clone()
    };
    cell.get_or_init(|| {
        let prepared = favicon::load(url, &PIXELS).ok()?;
        let images = (prepared.pngs.into_iter())
            .map(|(size, png)| (size, Arc::new(Image::from_bytes(ImageFormat::Png, png))))
            .collect();
        let drawn = Drawn {
            sharp: prepared.side >= SHARP,
            images,
        };
        Some((prepared.side, drawn))
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(sizes: &[u32]) -> Drawn {
        let images = sizes
            .iter()
            .map(|size| {
                let bytes = size.to_le_bytes().to_vec();
                (*size, Arc::new(Image::from_bytes(ImageFormat::Png, bytes)))
            })
            .collect();
        Drawn {
            sharp: true,
            images,
        }
    }

    #[test]
    fn favicon_sizes_are_picked_for_twice_their_points() {
        let icon = drawn(&PIXELS);
        let side = |points: f32| {
            let image = icon.at(points);
            u32::from_le_bytes(image.bytes().try_into().unwrap())
        };
        assert_eq!(side(16.), 32);
        assert_eq!(side(20.), 40);
        assert_eq!(side(18.), 40);
        assert_eq!(side(24.), 48);
        // Bigger than any drawn: the biggest.
        assert_eq!(side(40.), 48);
    }

    #[gpui::test]
    fn favicons_make_no_requests_in_tests(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            assert!(icon("https://a.test/favicon.ico", 16., cx).is_none());
            offer(
                "https://a.test/favicon.ico",
                &["https://a.test/favicon.ico".into()],
                "https://a.test/",
                cx,
            );
            assert!(icon("https://a.test/favicon.ico", 16., cx).is_none());
            let store = store(cx);
            let store = store.read(cx);
            assert!(matches!(
                store.icons.get("https://a.test/favicon.ico"),
                Some(Icon::Failed)
            ));
            assert!(store.loads.lock().unwrap().is_empty());
        });
    }
}
