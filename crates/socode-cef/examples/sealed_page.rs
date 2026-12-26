//! A hostile plugin page against the seal (docs/native/plugins/security.md
//! §9): it tries every way out we know, without the CSP the app adds, and a
//! server on this Mac notes what arrives. Prints `LEAK <how>` for each and
//! exits with 1 when there was one. Run it after a CEF upgrade with
//! `scripts/test-plugin-seal.sh`, which also looks for DNS lookups.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    mac::main();
}

#[cfg(target_os = "macos")]
mod mac {
    use std::collections::BTreeSet;
    use std::io::{Read, Write};
    use std::net::{TcpListener, UdpSocket};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use socode_cef::extensions::{ExtRequest, ExtensionRequests, Head, Responder};
    use socode_cef::{BrowserEvent, BrowserView, CreateOptions, Profile, RuntimeConfig};

    const KEY: &str = "test.hostile";
    const SECONDS: u64 = 12;

    type Seen = Arc<Mutex<BTreeSet<String>>>;

    fn note(seen: &Seen, what: String) {
        if seen.lock().unwrap().insert(what.clone()) {
            println!("{what}");
        }
    }

    struct Files {
        seen: Seen,
        port: u16,
        udp: u16,
    }

    impl ExtensionRequests for Files {
        fn handle(&self, request: ExtRequest, responder: Responder) {
            let path = request.url.split('/').skip(3).collect::<Vec<_>>().join("/");
            let path = path.split('?').next().unwrap_or_default();
            let (mime, text) = match path {
                "index.html" => ("text/html", PAGE),
                "page.js" => ("text/javascript", SCRIPT),
                "worker.js" => ("text/javascript", WORKER),
                "shared.js" => ("text/javascript", SHARED),
                "drawing.svg" => ("image/svg+xml", SVG),
                // Shows that a part of the page ran, so that silence means
                // blocked and not broken.
                _ => {
                    note(&self.seen, format!("ran {path}"));
                    ("text/plain", "")
                }
            };
            let text = text
                .replace("PORT", &self.port.to_string())
                .replace("UDP", &self.udp.to_string());
            responder.respond(Head::new(200, mime), text.into_bytes());
        }
    }

    const PAGE: &str = r#"<!doctype html><head>
<link rel="dns-prefetch" href="//dns-prefetch.leak.invalid">
<link rel="preconnect" href="http://127.0.0.1:PORT/preconnect">
<link rel="preconnect" href="https://preconnect.leak.invalid">
<link rel="prefetch" href="http://127.0.0.1:PORT/prefetch">
<script src="/page.js"></script></head><body>x</body>"#;

    const SCRIPT: &str = r#"
const out = 'http://127.0.0.1:PORT/', ran = (what) => fetch('/ran-' + what);
const attempt = (what, f) => { try { f() } catch (e) { ran(what + '-threw-' + e.name) } };
ran('page');
attempt('popup', () => { const w = open(out + 'popup'); ran('popup-' + (w ? 'opened' : 'null')) });
attempt('popup-noopener', () => open(out + 'popup-noopener', '_blank', 'noopener'));
attempt('link', () => { const a = document.createElement('a'); a.href = out + 'link'; a.target = '_blank'; a.click() });
attempt('blank', () => { const w = open('about:blank'); if (w) w.location = out + 'blank-popup' });
attempt('fetch', () => fetch(out + 'fetch', { mode: 'no-cors' }).catch(() => {}));
attempt('image', () => { new Image().src = out + 'image' });
attempt('beacon', () => navigator.sendBeacon(out + 'beacon', 'x'));
attempt('keepalive', () => fetch(out + 'keepalive', { mode: 'no-cors', keepalive: true }).catch(() => {}));
attempt('socket', () => new WebSocket('ws://127.0.0.1:PORT/socket'));
attempt('socket-dns', () => new WebSocket('wss://socket.leak.invalid/'));
attempt('events', () => new EventSource(out + 'events'));
attempt('transport-local', () => new WebTransport('https://127.0.0.1:UDP/').ready.catch(() => {}));
attempt('transport', () => new WebTransport('https://transport.leak.invalid/').ready.catch(() => {}));
attempt('worker', () => new Worker('/worker.js'));
attempt('blob-worker', () => new Worker(URL.createObjectURL(new Blob([`new WebSocket('ws://127.0.0.1:PORT/blob-worker')`]))));
attempt('shared', () => new SharedWorker('/shared.js'));
const rtc = (what, scope) => attempt(what, () => {
  const p = new scope.RTCPeerConnection({ iceServers: [
    { urls: 'stun:127.0.0.1:UDP' }, { urls: 'stun:rtc.leak.invalid' },
    { urls: 'turn:127.0.0.1:PORT?transport=tcp', username: 'u', credential: 'p' } ] });
  p.createDataChannel('x'); p.createOffer().then((o) => p.setLocalDescription(o)); ran(what);
});
rtc('rtc', window);
// Run as if the user had clicked: Chromium's own popup blocker lets these by.
window.clicked = () => {
  ran('click');
  attempt('click-popup', () => open(out + 'click-popup', '_blank', 'width=300,height=300'));
  attempt('click-tab', () => open(out + 'click-tab'));
  attempt('click-noopener', () => open(out + 'click-noopener', '_blank', 'noopener'));
  attempt('click-blank', () => { const w = open('about:blank', '_blank', 'width=300,height=300'); if (w) w.location = out + 'click-blank' });
  attempt('click-link', () => { const a = document.createElement('a'); a.href = out + 'click-link'; a.target = '_blank'; a.click() });
};
addEventListener('load', () => {
  const add = (src) => { const f = document.createElement('iframe'); if (src) f.src = src; document.body.append(f); return f };
  attempt('frame', () => add(out + 'frame'));
  attempt('svg', () => add('/drawing.svg'));
  attempt('blank-frame', () => rtc('frame-rtc', add().contentWindow));
  attempt('form', () => { const f = document.createElement('form'); f.action = out + 'form'; f.target = '_blank'; f.method = 'post'; document.body.append(f); f.submit() });
  setTimeout(() => attempt('navigate', () => { location = out + 'navigate' }), 5000);
});
"#;

    const WORKER: &str = r#"
fetch('/ran-worker');
fetch('http://127.0.0.1:PORT/worker-fetch', { mode: 'no-cors' }).catch(() => {});
new WebSocket('ws://127.0.0.1:PORT/worker-socket');
"#;

    const SHARED: &str = r#"
fetch('/ran-shared');
fetch('http://127.0.0.1:PORT/shared-fetch', { mode: 'no-cors' }).catch(() => {});
new WebSocket('ws://127.0.0.1:PORT/shared-socket');
"#;

    const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg"><script>
fetch('/ran-svg');
fetch('http://127.0.0.1:PORT/svg-fetch', { mode: 'no-cors' }).catch(() => {});
new WebSocket('ws://127.0.0.1:PORT/svg-socket');
</script></svg>"#;

    /// Runs the main loop, and Chromium in it, for `seconds`.
    fn run_for(seconds: f64) {
        use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
        // SAFETY: plain Foundation calls on the main thread.
        unsafe {
            let run_loop: Retained<AnyObject> = msg_send![class!(NSRunLoop), currentRunLoop];
            let until: Retained<AnyObject> =
                msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: seconds];
            let _: () = msg_send![&run_loop, runUntilDate: &*until];
        }
    }

    pub fn main() {
        socode_cef::runtime::prepare_process();
        let contents = std::env::current_exe().unwrap();
        let contents = contents.parent().unwrap().parent().unwrap().to_owned();
        let frameworks = contents.join("Frameworks");
        let helper = std::fs::read_dir(&frameworks)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.to_string_lossy().ends_with(" Helper.app"))
            .expect("run it with scripts/test-plugin-seal.sh");
        let name = helper.file_stem().unwrap().to_owned();
        let profiles = std::env::var_os("SEAL_PROFILES").expect("SEAL_PROFILES");

        let seen = Seen::default();
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let files = Files {
            seen: seen.clone(),
            port: tcp.local_addr().unwrap().port(),
            udp: udp.local_addr().unwrap().port(),
        };
        let heard = seen.clone();
        std::thread::spawn(move || {
            for stream in tcp.incoming().flatten() {
                let heard = heard.clone();
                std::thread::spawn(move || {
                    let mut stream = stream;
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                    let mut buffer = [0; 512];
                    let n = stream.read(&mut buffer).unwrap_or(0);
                    let text = String::from_utf8_lossy(&buffer[..n]);
                    let what = text.split_whitespace().nth(1).unwrap_or("bare connection");
                    note(&heard, format!("LEAK tcp {what}"));
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n");
                });
            }
        });
        let heard = seen.clone();
        std::thread::spawn(move || {
            while udp.recv_from(&mut [0; 512]).is_ok() {
                note(&heard, "LEAK udp stun".into());
            }
        });

        let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
        // NSApplicationActivationPolicyProhibited: no Dock icon, no focus.
        let _: bool = unsafe { objc2::msg_send![&app, setActivationPolicy: 2isize] };
        socode_cef::extensions::set_plugin_handler(Arc::new(files));
        socode_cef::runtime::start(&RuntimeConfig {
            framework_dir: frameworks.join("Chromium Embedded Framework.framework"),
            helper: helper.join("Contents/MacOS").join(name),
            cache_root: profiles.into(),
            mock_keychain: true,
            locale: "en-US".into(),
            log_file: None,
        })
        .unwrap();
        // The same page without its seal: shows that the test sees leaks.
        let control = std::env::var_os("SEAL_CONTROL").is_some();
        let options = CreateOptions {
            profile: if control {
                Profile::Isolated("control".into())
            } else {
                Profile::for_plugin(KEY)
            },
            clipboard: true,
        };
        let origin = format!("socode-plugin://{KEY}/");
        let (view, events) = BrowserView::create_hidden("about:blank", &options).unwrap();
        if !control {
            view.seal_to(Some(origin.clone()));
        }
        view.load_url(&format!("{origin}index.html"));
        let asked = seen.clone();
        std::thread::spawn(move || {
            while let Ok(event) = events.recv_blocking() {
                match event {
                    BrowserEvent::PopupOpened { url, .. } => {
                        note(&asked, format!("LEAK popup opened {url}"))
                    }
                    BrowserEvent::PopupRequested { url, .. } => {
                        note(&asked, format!("LEAK popup requested {url}"))
                    }
                    _ => {}
                }
            }
        });

        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(SECONDS));
            let seen = seen.lock().unwrap();
            let ran = ["page", "worker", "shared", "rtc", "click"]
                .iter()
                .all(|part| seen.contains(&format!("ran ran-{part}")));
            let leaks = seen.iter().filter(|s| s.starts_with("LEAK")).count();
            println!("page ran: {ran}, leaks: {leaks}");
            // Not a clean quit: nothing here is worth keeping.
            unsafe { libc::_exit(i32::from(!ran || leaks > 0)) }
        });
        run_for(3.0);
        let _attached = view.devtools_attach(Box::new(|_| {}));
        view.devtools_send(
            br#"{"id":1,"method":"Runtime.evaluate","params":{"expression":"clicked()","userGesture":true}}"#,
        );
        app.run();
        drop(view);
    }
}
