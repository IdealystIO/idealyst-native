//! `/platforms/server`: server functions and where they run.

use idealyst::{component, ui, Element};

use super::{NotYet, PlatformHeader, Topics};
use crate::code::CodeSample;
use crate::styles::{Body, Inner, Section, TopicBody, TopicHead, TopicList, TopicRow, H2, H3};

pub fn page() -> Element {
    super::super::page_meta(
        "Server · idealyst",
        "Server functions and server-side rendering for an idealyst app.",
    );
    ui! {
        view {
            PlatformHeader(
                name = "Server",
                lead = "Not a screen, but part of the app: server functions and server-side \
                        rendering, written in Rust beside the components that use them.",
                cmd = "cargo build --release --bin server --features server",
            )
            ServerFunctions()
            Topics(title = "Extractors and typed errors", intro = ASK_INTRO, items = ASK, panel = true)
            Topics(title = "Middleware, guards, rate limits and sessions", intro = RULES_INTRO, items = RULES, panel = false)
            Topics(title = "Credentials, batching, cancelling, mocks and versions", intro = "", items = CLIENT, panel = true)
            Topics(title = "WebSockets and server-sent events", intro = STREAMS_INTRO, items = STREAMS, panel = false)
            Topics(title = "Running the server under idealyst dev", intro = "", items = DEV, panel = true)
            Topics(title = "Jobs, pubsub, email, push and cache", intro = "", items = SDKS, panel = false)
            NotYet(title = "Not yet supported on the server", items = GAPS, panel = true)
        }
    }
}

/// A server function and the component that calls it: the text of
/// `server_sample.rs`, which the tests compile, so the sample is real code.
const SERVER_SAMPLE: &str = include_str!("server_sample.rs");

/// One place a server function can run.
struct Host {
    name: &'static str,
    what: &'static str,
}

const HOSTS: [Host; 3] = [
    Host {
        name: "Your own server",
        what: "server::router() is an axum router. Serve it on its own, or mount it in your \
binary beside your own routes and static files.",
    },
    Host {
        name: "AWS Lambda",
        what: "idealyst build --serverless-lambda wraps the same functions in a Lambda \
bootstrap, with a Docker image that runs it locally. Plain calls only: no streams.",
    },
    Host {
        name: "Under idealyst dev",
        what: "idealyst dev builds your server binary, serves the app from it, and restarts \
it when you save.",
    },
];

#[component]
fn ServerFunctions() -> Element {
    ui! {
        view(style = Section()) {
            view(style = Inner()) {
                text(style = H2()) { "Server functions in a component" }
                text(style = Body()) {
                    "Write the backend as async functions beside the components that call \
                     them. Calls are typed end to end: change a signature and every caller \
                     stops compiling, on every platform."
                }
                CodeSample(source = SERVER_SAMPLE)
                text(style = H3()) { "Hosting: your own server or AWS Lambda" }
                view(style = TopicList()) {
                    for h in HOSTS.iter() {
                        view(style = TopicRow()) {
                            text(style = TopicHead()) { h.name }
                            text(style = TopicBody()) { h.what }
                        }
                    }
                }
            }
        }
    }
}

const ASK_INTRO: &str = "Arguments the client sends are serialized. Anything else the function \
needs is injected on the server and left out of the client's signature.";

const ASK: &[(&str, &str)] = &[
    ("State<T>", "Shared state you install at startup, such as a database pool."),
    ("Auth<T>", "The signed-in user. A call without one gets 401."),
    ("Role<M>", "401 when signed out, 403 when signed in without the role."),
    ("Headers, Cookies", "The request's headers and cookies. server::set_cookie sets one, httpOnly and Secure by default."),
    ("Your own types", "Implement FromContext, or turn a resource into an extractor with server_kit::context!."),
    (
        "Typed errors",
        "A function returns ServerError<E>. Your own error E travels to the client, beside \
network, server and version errors, so the caller matches on one enum.",
    ),
];

const RULES_INTRO: &str = "server-kit adds the rules most servers need. Each one runs for single \
calls, batches and streams alike.";

const RULES: &[(&str, &str)] = &[
    ("Middleware", "A chain that runs in the order you register it."),
    (
        "Tags and guards",
        "Tag a function, as in #[server(tags(admin))], and guards check the tag, a path prefix, \
a role or the request's origin.",
    ),
    (
        "Rate limits",
        "tags(limit = \"30/min\") gives each caller a budget per function. Over it, the call \
gets 429. Counts live in memory or Redis.",
    ),
    (
        "Sessions",
        "A cookie for the browser and a bearer token for native apps, from the same server, \
with expiry and logout.",
    ),
    ("Logging", "One record per call: path, tags, outcome and time taken."),
];

const CLIENT: &[(&str, &str)] = &[
    (
        "Credentials and timeouts",
        "server::configure sets the bearer token, a timeout, and one place to see every failed \
call, for example to send a 401 to sign-in.",
    ),
    ("Batching", "server::batch sends several calls in one request."),
    (
        "Cancelling",
        "A call made for a screen can be cancelled when the screen goes away. It resolves as \
Cancelled.",
    ),
    (
        "Mocks",
        "server::mock answers calls without a server, for previews, stories and tests.",
    ),
    (
        "Versions",
        "Each call carries a hash of its types. Added fields keep working; when the client is \
too old to decode a reply, it gets IncompatibleVersion.",
    ),
];

const STREAMS_INTRO: &str = "On your own server, a function can also stream. The client gets \
signals that update as messages arrive, closed when the component unmounts.";

const STREAMS: &[(&str, &str)] = &[
    ("#[subscription]", "Server to client over a WebSocket."),
    ("#[channel]", "Both ways over a WebSocket."),
    (
        "#[sse]",
        "Server to client over plain HTTP, for networks that block WebSockets. Browsers \
reconnect on their own.",
    ),
];

const DEV: &[(&str, &str)] = &[
    (
        "One origin",
        "Set server_bin in Cargo.toml and idealyst dev builds and runs your server, serving the \
app and the API from one port.",
    ),
    (
        "Native apps find it",
        "iOS and Android apps get the server's address automatically, including over USB.",
    ),
    (
        "Saving server code",
        "A change inside a server function restarts only the server. The page keeps its state. \
If the new code doesn't compile, the old server keeps running.",
    ),
];

const SDKS: &[(&str, &str)] = &[
    ("jobs", "Background jobs with a typed enqueue. Queues in memory, Redis, Postgres or SQS."),
    ("pubsub", "Fan-out to every subscriber, across server instances."),
    ("email", "Email templates written with ui!, sent through SES."),
    ("push", "Push notifications through Web Push, APNs and FCM."),
    ("cache", "A key-value store with expiry, in memory or Redis."),
];

const GAPS: &[&str] = &[
    "Streams on Lambda. WebSockets and server-sent events need your own server.",
    "Serverless platforms other than AWS Lambda.",
    "Production serving from the SSR binary. Its built-in server is for preview, and it doesn't \
serve server functions; mount the SSR output in your own server instead.",
    "Push to Safari and Firefox, and SES sending, are not yet tested live.",
];
