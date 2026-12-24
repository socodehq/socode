//! The colour at the top of a page, which Browser mode's bar over it takes
//! (`shell/browse_layout.rs`), so the two read as one surface.
use super::{BrowserPage, CdpClient};
use gpui::Context;
use serde_json::json;
use std::{rc::Rc, time::Duration};

/// A world of its own: the page cannot see the script or change what it uses.
const WORLD: &str = "socode-tone";
/// What the page paints under the middle of its top edge; else its document's
/// colour, else the one it names in `theme-color`. A canvas turns any CSS
/// colour into bytes. A page that paints nothing is white.
const READ: &str = r#"(() => {
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = 1;
  const pen = canvas.getContext('2d', {willReadFrequently: true});
  const solid = css => {
    if (!css) return null;
    pen.clearRect(0, 0, 1, 1);
    pen.fillStyle = 'rgba(0,0,0,0)';
    pen.fillStyle = css;
    pen.fillRect(0, 0, 1, 1);
    const [r, g, b, a] = pen.getImageData(0, 0, 1, 1).data;
    return a > 250 ? (r << 16) | (g << 8) | b : null;
  };
  let at = document.elementFromPoint(innerWidth / 2, 2);
  for (; at; at = at.parentElement) {
    const found = solid(getComputedStyle(at).backgroundColor);
    if (found !== null) return found;
  }
  for (const root of [document.body, document.documentElement]) {
    const found = root && solid(getComputedStyle(root).backgroundColor);
    if (found !== null && found !== undefined) return found;
  }
  const named = document.querySelector('meta[name="theme-color"]');
  const found = solid(named && named.content);
  if (found !== null) return found;
  return matchMedia('(prefers-color-scheme: dark)').matches
    && getComputedStyle(document.documentElement).colorScheme.includes('dark')
    ? 0x121212 : 0xffffff;
})()"#;

async fn read(cdp: Rc<CdpClient>) -> Option<u32> {
    let tree = cdp.call("Page.getFrameTree", json!({}), None).await.ok()?;
    let frame = tree["frameTree"]["frame"]["id"].as_str()?.to_owned();
    let world = cdp
        .call(
            "Page.createIsolatedWorld",
            json!({"frameId": frame, "worldName": WORLD, "grantUniveralAccess": false}),
            None,
        )
        .await
        .ok()?;
    let context = world["executionContextId"].as_i64()?;
    let answer = cdp
        .call(
            "Runtime.evaluate",
            json!({"expression": READ, "contextId": context, "returnByValue": true}),
            None,
        )
        .await
        .ok()?;
    color(&answer["result"]["value"])
}

/// A page's answer as a colour; anything else is no answer.
fn color(value: &serde_json::Value) -> Option<u32> {
    value
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value <= 0xffffff)
}

/// How long a page has to repaint itself after the system turned light or dark.
const RESTYLE: Duration = Duration::from_millis(400);

impl BrowserPage {
    /// Reads the page's colour again, in Browser mode.
    pub(crate) fn read_tone(&mut self, cx: &mut Context<Self>) {
        self.read_tone_after(Duration::ZERO, cx);
    }

    fn read_tone_after(&mut self, wait: Duration, cx: &mut Context<Self>) {
        if !self.nav_in_sidebar {
            return;
        }
        let Some(cdp) = self.cdp() else {
            return;
        };
        let url = self.url.clone();
        self.tone_read = Some((url.clone(), crate::theme::is_light()));
        cx.spawn(async move |this, cx| {
            if !wait.is_zero() {
                cx.background_executor().timer(wait).await;
            }
            let tone = read(cdp).await;
            let _ = this.update(cx, |page, cx| {
                // The answer is of the page that was asked.
                if page.url == url && tone.is_some() && page.tone != tone {
                    page.tone = tone;
                    cx.emit(super::PageChanged);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Reads the colour of a page that loaded outside Browser mode, and
    /// again once the app turned light or dark: with the System theme it turns
    /// with the system, which is what pages follow.
    pub(crate) fn ensure_tone(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.url.is_empty() {
            return;
        }
        let light = crate::theme::is_light();
        match &self.tone_read {
            Some((url, was)) if *url == self.url => {
                if *was != light {
                    self.read_tone_after(RESTYLE, cx);
                }
            }
            _ => self.read_tone(cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_colour_is_taken_from_the_page() {
        assert_eq!(color(&json!(0x0d1117)), Some(0x0d1117));
        assert_eq!(color(&json!(0xffffff)), Some(0xffffff));
        for value in [json!(0x1000000), json!(-1), json!("red"), json!(null)] {
            assert_eq!(color(&value), None, "{value}");
        }
    }
}
