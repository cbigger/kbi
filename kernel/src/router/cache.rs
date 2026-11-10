//! The listing cache (ADR-0015 d2 to d5; architecture.md section 12.4).
//!
//! After every complete live listing, the router asks the driver to write the
//! server's cache document: the raw entries of every listing it holds for
//! that server, and the server's own instructions. At startup the driver feeds
//! the documents back. A cached listing counts as loaded, so agents are
//! answered without starting the server. It is trusted until the server is
//! next reached: when a session to it becomes ready, cached listings are
//! fetched live, and any change is fanned out.

use serde_json::{json, Map, Value};

use super::table::ListKind;
use super::{Output, Router, SessionId};

/// The cache document format.
pub const CACHE_VERSION: u64 = 1;

const KINDS: [ListKind; 4] = [
    ListKind::Tools,
    ListKind::Prompts,
    ListKind::Resources,
    ListKind::Templates,
];

impl Router {
    /// The cache document for `server`, from what the router holds.
    fn cache_document(&self, server: &str) -> Value {
        let mut listings = Map::new();
        for kind in KINDS {
            if let Some(l) = self.listings.get(&(server.to_string(), kind)) {
                let items: Vec<Value> = l.entries.iter().map(|e| e.def.clone()).collect();
                listings.insert(
                    kind.result_key().to_string(),
                    json!({ "items": items, "truncated": l.truncated }),
                );
            }
        }
        let (instructions, cut) = match self.server_instructions.get(server) {
            Some((text, cut)) => (Some(text.clone()), *cut),
            None => (None, false),
        };
        json!({
            "version": CACHE_VERSION,
            "server": server,
            "instructions": instructions,
            "instructionsTruncated": cut,
            "listings": listings,
        })
    }

    /// Ask the driver to replace `server`'s cache file.
    pub(super) fn write_cache(&mut self, server: &str) {
        let document = self.cache_document(server);
        self.out.push(Output::WriteListingCache {
            server: server.to_string(),
            document,
        });
    }

    /// A cache document read at startup. Documents for servers that are not
    /// installed, of another version, or naming another server are ignored,
    /// as are listings the router already holds live.
    pub(super) fn cache_loaded(&mut self, server: String, document: Value) {
        if !self.catalog.contains(&server)
            || document.get("version").and_then(Value::as_u64) != Some(CACHE_VERSION)
            || document.get("server").and_then(Value::as_str) != Some(server.as_str())
        {
            return;
        }
        for kind in KINDS {
            let held_live = self
                .listings
                .get(&(server.clone(), kind))
                .is_some_and(|l| !l.from_cache);
            let entry = &document["listings"][kind.result_key()];
            let Some(items) = entry.get("items").and_then(Value::as_array) else {
                continue;
            };
            if held_live {
                continue;
            }
            let truncated = entry
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            self.store_listing(&server, kind, items.clone(), truncated, true);
        }
        if let Some(text) = document.get("instructions").and_then(Value::as_str) {
            let cut = document
                .get("instructionsTruncated")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            self.server_instructions
                .entry(server)
                .or_insert_with(|| (text.to_string(), cut));
        }
    }

    /// A session became ready: fetch live any listing of its server that
    /// came from the cache.
    pub(super) fn refresh_cached(&mut self, session: SessionId) {
        let Some(server) = self
            .sessions
            .get(&session)
            .map(|s| s.target.server().to_string())
        else {
            return;
        };
        for kind in KINDS {
            let cached = self
                .listings
                .get(&(server.clone(), kind))
                .is_some_and(|l| l.from_cache);
            if cached {
                self.start_fetch_on(session, &server, kind);
            }
        }
    }
}
