// The `notifications` SDK's service-worker handlers: what the user does with
// a notification the page showed through `registration.showNotification`
// (src/web.rs), and the pushes the `push` server SDK sends (below). Each
// response is delivered on the "notifications" channel
// (`self.idealyst.deliver`), which holds it until a page is listening — so
// a click with no tab open still reaches the page it opens.
//
// A notification is ours when its `data.idealyst` is set; `data` carries the
// id, the app payload, and the ids of actions that must not open the app.
const CHANNEL = "notifications";

function ours(notification) {
  const d = notification.data;
  return d && d.idealyst ? d : null;
}

// Focus the most relevant open page, or open the app. Called first thing in
// the click handler: browsers only allow `focus` / `openWindow` while the
// click's user activation lasts.
async function bringUpTheApp() {
  const clients = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
  const rank = (c) => (c.focused ? 0 : c.visibilityState === "visible" ? 1 : 2);
  clients.sort((a, b) => rank(a) - rank(b));
  if (clients[0]) {
    try {
      await clients[0].focus();
      return;
    } catch (_) {
      // Not focusable (no user activation left): the message still goes out.
    }
  }
  if (!clients.length) await self.clients.openWindow(self.registration.scope);
}

self.addEventListener("notificationclick", (event) => {
  const d = ours(event.notification);
  if (!d) return;
  event.notification.close();
  const action = event.action ? "action:" + event.action : "open";
  const background = !!event.action && (d.background || []).includes(event.action);
  const opening = background ? Promise.resolve() : bringUpTheApp();
  const delivered = self.idealyst.deliver(CHANNEL, { id: d.id, action, payload: d.payload || {} });
  event.waitUntil(Promise.all([opening, delivered]));
});

// Fired when the user dismisses the notification — not when the page or this
// worker calls `close()`, and not when it merely leaves the screen.
self.addEventListener("notificationclose", (event) => {
  const d = ours(event.notification);
  if (!d) return;
  event.waitUntil(self.idealyst.deliver(CHANNEL, { id: d.id, action: "dismiss", payload: d.payload || {} }));
});

// A push sent by the `push` server SDK: shown the way the page's `notify`
// shows one through this worker (src/web.rs), so its click, buttons and
// dismissal reach the app through the handlers above. The payload:
//
//   { "idealyst": 1, "id"?, "title", "body", "subtitle"?, "data"?: {k: v},
//     "actions"?: [{ "id", "title", "opens_app"?, … }],
//     "priority"?: "low" | "high" | "urgent", "silent"?, "image"?,
//     "group"?, "alert_once"? }
//
// (`push` crate, `PushMessage::client_payload`.) Fields the web can't show
// — a reply field, the group — are dropped, as for a local post. A push
// without `idealyst` is someone else's: left to the app's own handlers.
let pushSeq = 0;

async function showPush(m) {
  const id = typeof m.id === "string" && m.id ? m.id : "push-" + Date.now().toString(36) + "." + ++pushSeq;
  const actions = Array.isArray(m.actions) ? m.actions : [];
  const options = {
    // Web has no subtitle field: it is the body's first line.
    body: m.subtitle ? m.subtitle + "\n" + (m.body || "") : m.body || "",
    renotify: true,
    data: {
      idealyst: 1,
      id,
      payload: m.data || {},
      background: actions.filter((a) => a.opens_app === false).map((a) => a.id),
    },
  };
  if (actions.length) options.actions = actions.map((a) => ({ action: a.id, title: a.title }));
  if (m.silent) options.silent = true;
  if (m.priority === "urgent") options.requireInteraction = true;
  if (m.image) options.image = m.image;
  // Replacing, as src/web.rs: a fresh tag per post with the ones shown for
  // the id closed after it is shown, or with `alert_once` the shown one's
  // tag without `renotify`.
  const shown = (await self.registration.getNotifications()).filter(
    (n) => n.data && n.data.idealyst && n.data.id === id,
  );
  let keep = null;
  if (m.alert_once && shown.length) {
    keep = shown[0];
    options.tag = keep.tag;
    options.renotify = false;
  } else {
    options.tag = id + "#" + Date.now().toString(36) + "." + ++pushSeq;
  }
  await self.registration.showNotification(m.title || "", options);
  for (const old of shown) if (old !== keep) old.close();
}

self.addEventListener("push", (event) => {
  let m = null;
  try {
    m = event.data ? event.data.json() : null;
  } catch (_) {
    return;
  }
  if (!m || !m.idealyst) return;
  event.waitUntil(showPush(m));
});
