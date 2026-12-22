//! Recorded scripts for clients that subscribe to REW's notifications.
use secs_rew::{RecordedTransport, Request, Response, RewError, Transport};
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// What a script expects as the callback address of `path`: the real one holds
/// the port and the random token the client's callback server chose.
pub fn callback(path: &str) -> String {
    format!("callback:/{path}")
}

/// Replays a script with every callback address written as [`callback`], after
/// checking that REW is told to forget the address it was given.
#[derive(Debug, Clone)]
pub struct StableCallbacks {
    recorded: RecordedTransport,
    subscribed: Arc<Mutex<BTreeMap<String, String>>>,
}

impl StableCallbacks {
    pub fn new(recorded: RecordedTransport) -> Self {
        Self {
            recorded,
            subscribed: Arc::default(),
        }
    }
    /// The address the client gave REW for `path`.
    #[allow(dead_code)] // Only the callback tests send to it themselves.
    pub fn address(&self, path: &str) -> String {
        self.subscribed.lock().unwrap()[path].clone()
    }
}

impl Transport for StableCallbacks {
    fn request(&self, request: &Request) -> Result<Response, RewError> {
        let mut request = request.clone();
        if let Some(body) = request.body.as_mut()
            && let Some(url) = body["url"].as_str().map(str::to_owned)
        {
            let path = url.rsplit('/').next().unwrap().to_owned();
            body["url"] = json!(callback(&path));
            let mut subscribed = self.subscribed.lock().unwrap();
            if request.path.ends_with("/unsubscribe") {
                assert_eq!(subscribed.get(&path), Some(&url));
            } else {
                subscribed.insert(path, url);
            }
        }
        self.recorded.request(&request)
    }
}
