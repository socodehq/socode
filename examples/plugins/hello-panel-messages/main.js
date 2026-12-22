// Hello Panel Messages: the worker side of an HTML panel. The page calls
// `socode.post(message)`; SOCode hands it here as `panel.message`, and what
// the handler returns resolves the page's promise. `socode.panel.post`
// sends the page a message of the worker's own: to one view (`info.view`)
// or, with the panel's id, to every open page of it.

let count = 0;
const later = new Set();

export default function activate(socode) {
  socode.panels.onMessage("messages", (message, info) => {
    count += 1;
    const text = message && typeof message.text === "string" ? message.text : "";
    // A second message, a moment later, to the page that asked.
    const timer = setTimeout(() => {
      later.delete(timer);
      socode.panel
        .post({ view: info.view, message: { kind: "later", text: `Still here after "${text}"` } })
        .catch((error) => console.log(`panel.post failed: ${error.message}`));
    }, 1000);
    later.add(timer);
    return { kind: "answer", text: text.toUpperCase(), count };
  });
  console.log("Hello Panel Messages started");
}

export function deactivate() {
  for (const timer of later) clearTimeout(timer);
  later.clear();
}
