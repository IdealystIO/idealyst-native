//! Send one push from the command line — to try a device's token by hand.
//!
//! ```text
//! cargo run -p push --example send -- --generate
//!     prints a new VAPID key pair (the public half is the client's
//!     `PushConfig::web_key`)
//!
//! cargo run -p push --example send -- <web|apple|android> <token> [chat]
//!     sends "Hello from the push SDK" (or, with `chat`, the gallery's chat
//!     notification with its buttons) to the client's `push_token()`
//! ```
//!
//! Credentials come from the environment, for the platform being sent to:
//!
//! - web: `VAPID_PRIVATE_KEY` (and `VAPID_SUBJECT`, default
//!   `mailto:push@example.com`)
//! - apple: `APNS_P8` (path to the `.p8`), `APNS_KEY_ID`, `APNS_TEAM_ID`,
//!   `APNS_TOPIC` (bundle id), `APNS_SANDBOX=1` for a development build
//! - android: `FCM_SERVICE_ACCOUNT` (path to the JSON key file)

use push::{ApnsEnvironment, ApnsKey, Device, FcmAccount, PushAction, PushMessage, Pusher, VapidKey};

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}"))
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--generate") {
        let key = VapidKey::generate();
        println!("public  (client PushConfig::web_key): {}", key.public_key());
        println!("private (VAPID_PRIVATE_KEY):          {}", key.private_key());
        return;
    }
    let (Some(platform), Some(token)) = (args.first(), args.get(1)) else {
        eprintln!("usage: send --generate | send <web|apple|android> <token> [chat]");
        std::process::exit(2);
    };
    let (pusher, device) = match platform.as_str() {
        "web" => {
            let key = VapidKey::from_private_key(&env("VAPID_PRIVATE_KEY")).expect("VAPID_PRIVATE_KEY");
            let subject = std::env::var("VAPID_SUBJECT").unwrap_or_else(|_| "mailto:push@example.com".into());
            (Pusher::new().web(key, subject), Device::Web(token.clone()))
        }
        "apple" => {
            let p8 = std::fs::read_to_string(env("APNS_P8")).expect("read APNS_P8");
            let key = ApnsKey::from_p8(&p8, env("APNS_KEY_ID"), env("APNS_TEAM_ID")).expect("APNs key");
            let environment =
                if std::env::var("APNS_SANDBOX").is_ok() { ApnsEnvironment::Sandbox } else { ApnsEnvironment::Production };
            (Pusher::new().apple(key, env("APNS_TOPIC"), environment), Device::Apple(token.clone()))
        }
        "android" => {
            let json = std::fs::read_to_string(env("FCM_SERVICE_ACCOUNT")).expect("read FCM_SERVICE_ACCOUNT");
            (Pusher::new().android(FcmAccount::from_json(&json).expect("service account")), Device::Android(token.clone()))
        }
        other => panic!("unknown platform {other:?}: web, apple or android"),
    };
    let message = if args.get(2).map(String::as_str) == Some("chat") {
        PushMessage::new("Sam", "Lunch at noon? (pushed)")
            .id("chat-sam")
            .with("chat", "sam")
            .group("chats")
            .action(PushAction::new("reply", "Reply").text_input("Send", "Message"))
            .action(PushAction::new("mute", "Mute").opens_app(false).destructive())
    } else {
        PushMessage::new("SDK gallery", "Hello from the push SDK").id("pushed").with("screen", "gallery")
    };
    match pusher.send(&device, &message).await {
        Ok(()) => println!("sent"),
        Err(e) => {
            eprintln!("failed: {e}");
            std::process::exit(1);
        }
    }
}
